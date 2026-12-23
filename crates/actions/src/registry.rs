// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! App-wide registry mapping stable action IDs to domain-owned invokers and capabilities.

use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};

use bevy_ecs::prelude::{Resource, World};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::descriptor::{
    ActionCatalogEntry, ActionDescriptor, ActionId, ActionInputKind, ActionObjectKind,
    ActionParameter, ActionParameterKind, ActionSurface,
};
use crate::feedback::{ActionFeedback, FeedbackState};
use crate::flash::{FLASH_LEVEL, FlashStates};
use crate::invocation::{
    ActionInput, ActionInvocation, ActionReference, ClientActionInvocation, InvocationDispatch,
    InvocationError,
};
use crate::source::ControlBehavior;

/// ID prefix reserved for actions hosted by connected Web UI clients.
pub const CLIENT_ACTION_PREFIX: &str = "ui.";

type RegisteredInvoker = Box<
    dyn Fn(&mut World, &ActionInvocation) -> Result<InvocationDispatch, InvocationError>
        + Send
        + Sync,
>;

type CapabilityResolver = Box<
    dyn Fn(&ActionReference) -> Result<Box<dyn Any + Send + Sync>, InvocationError> + Send + Sync,
>;

/// Reads the current normalized level an absolute action drives, for restoring after a flash.
type FlashLevelReader =
    Box<dyn Fn(&World, &ActionReference) -> Result<Option<f32>, InvocationError> + Send + Sync>;

/// Reads the live state of the target an action reference addresses.
type FeedbackReader =
    Box<dyn Fn(&World, &ActionReference) -> Result<ActionFeedback, InvocationError> + Send + Sync>;

/// Checks that a reference's arguments decode into the owning domain's argument type.
type ArgumentsCheck = Box<dyn Fn(&ActionReference) -> Result<(), InvocationError> + Send + Sync>;

/// Checks, without mutating the world, that one argument's addressed object exists.
type TargetValidator =
    Box<dyn Fn(&World, &serde_json::Value) -> Result<(), InvocationError> + Send + Sync>;

/// Finds the UID of the object an operator-facing ID names, failing when the value is not an ID
/// of that kind.
type UidResolver =
    Box<dyn Fn(&World, &serde_json::Value) -> serde_json::Result<Option<Uuid>> + Send + Sync>;

/// Finds the current operator-facing ID of the object with a UID.
type IdResolver = Box<dyn Fn(&World, Uuid) -> Option<serde_json::Value> + Send + Sync>;

/// Translates one object kind between operator-facing IDs and the UIDs arguments store.
struct IdentifierTranslation {
    resolve_uid: UidResolver,
    resolve_id: IdResolver,
}

/// One deterministic interpretation of an action, keyed by its output type.
struct RegisteredCapability {
    name: &'static str,
    resolve: CapabilityResolver,
}

/// Descriptor, live invoker, and capabilities registered by one owning domain.
struct RegisteredAction {
    descriptor: ActionDescriptor,
    invoker: RegisteredInvoker,
    check_arguments: ArgumentsCheck,
    capabilities: HashMap<TypeId, RegisteredCapability>,
    flash_level: Option<FlashLevelReader>,
    feedback: Option<FeedbackReader>,
}

/// App-wide registry of action descriptors and domain-owned invokers.
#[derive(Default, Resource)]
pub struct ActionRegistry {
    actions: BTreeMap<ActionId, RegisteredAction>,
    target_validators: HashMap<ActionObjectKind, TargetValidator>,
    target_identifier_translation: HashMap<ActionObjectKind, IdentifierTranslation>,
}

/// Returns whether an action ID is reserved for actions hosted by connected clients.
pub fn is_client_action(id: &ActionId) -> bool {
    id.as_str().starts_with(CLIENT_ACTION_PREFIX)
}

/// Decodes persisted action arguments into the owning domain's typed argument struct.
fn decode_arguments<A: DeserializeOwned>(action: &ActionReference) -> Result<A, InvocationError> {
    serde_json::from_value::<A>(action.arguments.clone()).map_err(|error| {
        InvocationError::new(
            "action.invalid_arguments",
            format!(
                "Invalid arguments for action '{}': {error}",
                action.id.as_str()
            ),
        )
    })
}

/// Returns a present, non-null argument stored under a parameter's name.
fn argument<'a>(action: &'a ActionReference, name: &str) -> Option<&'a serde_json::Value> {
    action.arguments.get(name).filter(|value| !value.is_null())
}

/// Builds the failure reported for one argument that does not fit its parameter.
fn invalid_argument(
    action: &ActionReference,
    parameter: &ActionParameter,
    reason: impl std::fmt::Display,
) -> InvocationError {
    InvocationError::new(
        "action.invalid_arguments",
        format!(
            "Invalid '{}' argument for action '{}': {reason}",
            parameter.label,
            action.id.as_str()
        ),
    )
    .with_details(serde_json::json!({ "parameter": parameter.name }))
}

/// Checks that a numeric argument is a number within its parameter's declared range.
///
/// Object references and text are left to the domain's typed decoding.
fn check_parameter_value(
    action: &ActionReference,
    parameter: &ActionParameter,
    value: &serde_json::Value,
) -> Result<(), InvocationError> {
    match parameter.kind {
        ActionParameterKind::Integer { min, max } => {
            let within = value.as_u64().is_some_and(|value| {
                value >= u64::from(min) && max.is_none_or(|max| value <= u64::from(max))
            });
            if within {
                return Ok(());
            }
            let range = max.map_or_else(|| format!("at least {min}"), |max| format!("{min}–{max}"));
            Err(invalid_argument(
                action,
                parameter,
                format!("expected a whole number {range}"),
            ))
        }
        ActionParameterKind::Number { min, max } => {
            if value
                .as_f64()
                .is_some_and(|value| (min..=max).contains(&value))
            {
                return Ok(());
            }
            Err(invalid_argument(
                action,
                parameter,
                format!("expected a number {min}–{max}"),
            ))
        }
        _ => Ok(()),
    }
}

/// Rejects binding or invoking an action from a surface its descriptor does not allow.
fn ensure_surface_allowed(
    descriptor: &ActionDescriptor,
    surface: ActionSurface,
) -> Result<(), InvocationError> {
    if descriptor.allows_surface(surface) {
        return Ok(());
    }
    let allowed = descriptor
        .surfaces
        .iter()
        .map(|surface| surface.label())
        .collect::<Vec<_>>()
        .join(", ");
    Err(InvocationError::new(
        "action.surface_not_allowed",
        format!(
            "'{}' cannot be invoked from {}; it only runs from: {allowed}",
            descriptor.label,
            surface.label()
        ),
    )
    .with_details(serde_json::json!({
        "surface": surface,
        "allowed_surfaces": descriptor.surfaces,
    })))
}

/// Lists the controller binding behaviors a registered action supports.
///
/// Triggers fire on press or release, and on Hold when they declare a release counterpart.
/// Absolute actions follow faders directly, and Flash when their level can be read back.
fn supported_behaviors(action: &RegisteredAction) -> Vec<ControlBehavior> {
    match action.descriptor.input {
        ActionInputKind::Trigger => {
            let mut behaviors = vec![ControlBehavior::Press, ControlBehavior::Release];
            if action.descriptor.hold_release.is_some() {
                behaviors.push(ControlBehavior::Hold);
            }
            behaviors
        }
        ActionInputKind::Momentary => vec![ControlBehavior::Hold],
        ActionInputKind::Absolute => {
            let mut behaviors = vec![ControlBehavior::Press];
            if action.flash_level.is_some() {
                behaviors.push(ControlBehavior::Flash);
            }
            behaviors
        }
    }
}

/// Returns the level a flash press or release drives an absolute action to.
///
/// A press captures the current level and returns full; a release returns the captured
/// level, or `None` while other flashes hold the target or after the level was moved.
///
/// A release always ends its hold, even when the level cannot be read because the target
/// vanished while held, so later flashes of a restored target still return to their level.
fn flash_level(
    world: &mut World,
    registered: &RegisteredAction,
    invocation: &ActionInvocation,
    pressed: bool,
) -> Result<Option<f32>, InvocationError> {
    let reader = registered.flash_level.as_ref().ok_or_else(|| {
        InvocationError::new(
            "action.flash_unsupported",
            format!("Action '{}' cannot flash", registered.descriptor.label),
        )
    })?;
    let current = reader(world, &invocation.action);
    let mut flashes = world.get_resource_or_insert_with(FlashStates::default);
    if pressed {
        flashes.press(&invocation.action, current?);
        Ok(Some(FLASH_LEVEL))
    } else {
        match current {
            Ok(current) => Ok(flashes.release(&invocation.action, current)),
            Err(error) => {
                flashes.release(&invocation.action, None);
                Err(error)
            }
        }
    }
}

impl ActionRegistry {
    /// Registers a typed action invoker owned by a domain.
    ///
    /// Prefer the lowering helpers on [`crate::ActionAppExt`], which route through tracked
    /// commands or untracked updates; direct invokers are for actions that need custom
    /// orchestration around those paths.
    ///
    /// # Panics
    ///
    /// Panics when another domain has already claimed the descriptor's stable ID.
    pub fn register<A, F>(&mut self, descriptor: ActionDescriptor, invoker: F)
    where
        A: DeserializeOwned + 'static,
        F: Fn(&mut World, A, &ActionInvocation) -> Result<InvocationDispatch, InvocationError>
            + Send
            + Sync
            + 'static,
    {
        assert!(
            !self.actions.contains_key(&descriptor.id),
            "action '{}' is already registered",
            descriptor.id.as_str()
        );
        let registered_invoker = move |world: &mut World, invocation: &ActionInvocation| {
            let arguments = decode_arguments::<A>(&invocation.action)?;
            invoker(world, arguments, invocation)
        };
        self.actions.insert(
            descriptor.id.clone(),
            RegisteredAction {
                descriptor,
                invoker: Box::new(registered_invoker),
                check_arguments: Box::new(|action| decode_arguments::<A>(action).map(drop)),
                capabilities: HashMap::new(),
                flash_level: None,
                feedback: None,
            },
        );
    }

    /// Registers a typed, deterministic capability separately from live invocation.
    ///
    /// `name` is the stable capability identifier published in the action catalog so clients
    /// can tell which actions support features such as deterministic timeline planning.
    ///
    /// # Panics
    ///
    /// Panics when the action ID is unknown or the capability output type is already registered.
    pub fn register_capability<A, C, F>(
        &mut self,
        action_id: &str,
        name: &'static str,
        capability: F,
    ) where
        A: DeserializeOwned + 'static,
        C: Send + Sync + 'static,
        F: Fn(A) -> Result<C, InvocationError> + Send + Sync + 'static,
    {
        let registered = self
            .actions
            .get_mut(&ActionId::new(action_id))
            .unwrap_or_else(|| {
                panic!("action '{action_id}' must be registered before capabilities")
            });
        let capability_type = TypeId::of::<C>();
        assert!(
            !registered.capabilities.contains_key(&capability_type),
            "action '{action_id}' already has capability '{name}'"
        );
        let resolve = move |action: &ActionReference| {
            capability(decode_arguments::<A>(action)?)
                .map(|value| Box::new(value) as Box<dyn Any + Send + Sync>)
        };
        registered.capabilities.insert(
            capability_type,
            RegisteredCapability {
                name,
                resolve: Box::new(resolve),
            },
        );
    }

    /// Resolves one deterministic capability without invoking live domain behavior.
    pub fn resolve_capability<C>(
        &self,
        action: &ActionReference,
    ) -> Result<Option<C>, InvocationError>
    where
        C: Send + Sync + 'static,
    {
        let registered = self.registered(&action.id)?;
        let Some(capability) = registered.capabilities.get(&TypeId::of::<C>()) else {
            return Ok(None);
        };
        let value = (capability.resolve)(action)?;
        value
            .downcast::<C>()
            .map(|value| Some(*value))
            .map_err(|_| {
                InvocationError::new(
                    "action.capability_type_mismatch",
                    format!(
                        "Action '{}' returned the wrong capability type",
                        action.id.as_str()
                    ),
                )
            })
    }

    /// Returns the descriptor registered for `id`, if any.
    pub fn get(&self, id: &ActionId) -> Option<&ActionDescriptor> {
        self.actions.get(id).map(|action| &action.descriptor)
    }

    /// Iterates all registered descriptors in stable action ID order.
    pub fn iter(&self) -> impl Iterator<Item = &ActionDescriptor> {
        self.actions.values().map(|action| &action.descriptor)
    }

    /// Builds the serializable catalog of descriptors and capability names.
    pub fn catalog(&self) -> Vec<ActionCatalogEntry> {
        self.actions
            .values()
            .map(|action| {
                let mut capabilities = action
                    .capabilities
                    .values()
                    .map(|capability| capability.name.to_string())
                    .collect::<Vec<_>>();
                capabilities.sort();
                ActionCatalogEntry {
                    descriptor: action.descriptor.clone(),
                    capabilities,
                    behaviors: supported_behaviors(action),
                }
            })
            .collect()
    }

    /// Resolves and invokes one action through its owning domain registration.
    ///
    /// Surface input is adapted to the action's declared input kind first; inputs that are
    /// valid but meaningless for the action (such as a trigger release) are ignored without
    /// reaching the domain.
    pub fn invoke(
        &self,
        world: &mut World,
        invocation: &ActionInvocation,
    ) -> Result<InvocationDispatch, InvocationError> {
        if is_client_action(&invocation.action.id) {
            let Some(input) = invocation.input.resolve_for(ActionInputKind::Trigger)? else {
                return Ok(InvocationDispatch::Ignored);
            };
            world.write_message(ClientActionInvocation {
                action: invocation.action.clone(),
                input,
                surface: invocation.surface,
                source: invocation.source_label(),
            });
            return Ok(InvocationDispatch::Accepted);
        }
        let registered = self.registered(&invocation.action.id)?;
        ensure_surface_allowed(&registered.descriptor, invocation.surface)?;
        let input = match (registered.descriptor.input, invocation.input) {
            (ActionInputKind::Absolute, ActionInput::Press | ActionInput::Release) => {
                let Some(level) = flash_level(
                    world,
                    registered,
                    invocation,
                    invocation.input == ActionInput::Press,
                )?
                else {
                    return Ok(InvocationDispatch::Ignored);
                };
                ActionInput::Scalar(level)
            }
            (kind, input) => match input.resolve_for(kind)? {
                Some(input) => input,
                None => return Ok(InvocationDispatch::Ignored),
            },
        };
        let resolved = ActionInvocation {
            input,
            ..invocation.clone()
        };
        (registered.invoker)(world, &resolved)
    }

    /// Registers how to read the current normalized level of an absolute action.
    ///
    /// Enables the Flash behavior: pressing pushes the action to full and releasing restores
    /// the level read on press.
    ///
    /// # Panics
    ///
    /// Panics when the action ID is unknown or the action is not absolute.
    pub fn register_flash_level<A, F>(&mut self, action_id: &str, reader: F)
    where
        A: DeserializeOwned + 'static,
        F: Fn(&World, A) -> Result<Option<f32>, InvocationError> + Send + Sync + 'static,
    {
        let registered = self
            .actions
            .get_mut(&ActionId::new(action_id))
            .unwrap_or_else(|| panic!("action '{action_id}' must be registered before its level"));
        assert_eq!(
            registered.descriptor.input,
            ActionInputKind::Absolute,
            "flash level for '{action_id}' requires an absolute action"
        );
        registered.flash_level = Some(Box::new(move |world, action| {
            reader(world, decode_arguments::<A>(action)?)
        }));
    }

    /// Registers how to read the live state of the target an action addresses, so bound
    /// controls can show it.
    ///
    /// # Panics
    ///
    /// Panics when the action ID is unknown.
    pub fn register_feedback<A, F>(&mut self, action_id: &str, reader: F)
    where
        A: DeserializeOwned + 'static,
        F: Fn(&World, A) -> Result<ActionFeedback, InvocationError> + Send + Sync + 'static,
    {
        let registered = self
            .actions
            .get_mut(&ActionId::new(action_id))
            .unwrap_or_else(|| {
                panic!("action '{action_id}' must be registered before its feedback")
            });
        registered.feedback = Some(Box::new(move |world, action| {
            reader(world, decode_arguments::<A>(action)?)
        }));
    }

    /// Returns what a control bound to `action` should show, or `None` when the action has
    /// no feedback, so surfaces leave such controls alone.
    ///
    /// A target that cannot be resolved, such as a deleted clip, reads as idle so its control
    /// goes dark instead of keeping a stale state. A target a Flash binding is holding reads
    /// as held.
    pub fn feedback(&self, world: &World, action: &ActionReference) -> Option<ActionFeedback> {
        let reader = self.actions.get(&action.id)?.feedback.as_ref()?;
        let mut feedback = reader(world, action).unwrap_or(ActionFeedback::IDLE);
        if world
            .get_resource::<FlashStates>()
            .is_some_and(|flashes| flashes.is_held(action))
        {
            feedback.state = FeedbackState::Held;
        }
        Some(feedback)
    }

    /// Returns the controller binding behaviors an action supports.
    ///
    /// Client-hosted `ui.*` actions fire on press or release; unknown actions support none.
    pub fn behaviors(&self, id: &ActionId) -> Vec<ControlBehavior> {
        if is_client_action(id) {
            return vec![ControlBehavior::Press, ControlBehavior::Release];
        }
        self.actions
            .get(id)
            .map(supported_behaviors)
            .unwrap_or_default()
    }

    /// Returns the action a Hold binding invokes on release, with the bound arguments.
    pub fn hold_release_action(&self, action: &ActionReference) -> Option<ActionReference> {
        let counterpart = self.get(&action.id)?.hold_release.clone()?;
        Some(ActionReference {
            id: counterpart,
            arguments: action.arguments.clone(),
        })
    }

    /// Validates that a stored binding can invoke its action before it is persisted.
    ///
    /// Applies [`Self::validate_reference`] and checks that the binding's source can drive
    /// the action's input kind. Actions in the reserved `ui.` namespace are hosted by
    /// connected clients and are accepted without a registration.
    pub fn validate_binding(
        &self,
        action: &ActionReference,
        surface: ActionSurface,
        can_drive: impl Fn(ActionInputKind) -> bool,
    ) -> Result<(), InvocationError> {
        self.validate_reference(action, surface)?;
        let Some(descriptor) = self.get(&action.id) else {
            return Ok(());
        };
        if !can_drive(descriptor.input) {
            let label = &descriptor.label;
            return Err(InvocationError::new(
                "action.input_incompatible",
                match descriptor.input {
                    ActionInputKind::Absolute => format!(
                        "'{label}' needs a number from a fader or knob, and this control does not send one"
                    ),
                    ActionInputKind::Momentary => {
                        format!("'{label}' needs a control that reports both press and release")
                    }
                    ActionInputKind::Trigger => format!("This control cannot trigger '{label}'"),
                },
            ));
        }
        Ok(())
    }

    /// Validates a stored action reference without resolving the objects it addresses.
    ///
    /// Checks that the action is registered, that `surface` may invoke it, and that its
    /// arguments fit its parameters (see [`Self::validate_arguments`]). Client-hosted `ui.*`
    /// actions are accepted without a registration.
    pub fn validate_reference(
        &self,
        action: &ActionReference,
        surface: ActionSurface,
    ) -> Result<(), InvocationError> {
        if is_client_action(&action.id) {
            return Ok(());
        }
        ensure_surface_allowed(&self.registered(&action.id)?.descriptor, surface)?;
        self.validate_arguments(action)
    }

    /// Validates that a reference's arguments fit the registered action's parameters.
    ///
    /// Every required argument must be present, numeric arguments must lie within their
    /// declared ranges, and the arguments must decode into the owning domain's typed
    /// argument struct, exactly as live invocation decodes them.
    pub fn validate_arguments(&self, action: &ActionReference) -> Result<(), InvocationError> {
        if is_client_action(&action.id) {
            return Ok(());
        }
        let registered = self.registered(&action.id)?;
        for parameter in &registered.descriptor.parameters {
            match argument(action, &parameter.name) {
                Some(value) => check_parameter_value(action, parameter, value)?,
                None if parameter.required => {
                    return Err(InvocationError::new(
                        "action.missing_argument",
                        format!(
                            "Action '{}' requires the '{}' argument",
                            action.id.as_str(),
                            parameter.label
                        ),
                    )
                    .with_details(serde_json::json!({ "parameter": parameter.name })));
                }
                None => {}
            }
        }
        (registered.check_arguments)(action)
    }

    /// Registers the read-only validator that checks arguments addressing one object kind.
    ///
    /// The plugin that owns the objects registers it once, such as clips for its clip kind.
    /// `validator` receives the decoded argument and reports a structured failure, typically
    /// `*.not_found`, when the addressed object is missing.
    ///
    /// # Panics
    ///
    /// Panics when a validator is already registered for the kind.
    pub fn register_target_validator<T, F>(&mut self, kind: ActionObjectKind, validator: F)
    where
        T: DeserializeOwned + 'static,
        F: Fn(&World, T) -> Result<(), InvocationError> + Send + Sync + 'static,
    {
        assert!(
            !self.target_validators.contains_key(&kind),
            "a target validator for {kind} is already registered"
        );
        let label = kind.clone();
        self.target_validators.insert(
            kind,
            Box::new(move |world, value| {
                let target = serde_json::from_value::<T>(value.clone()).map_err(|error| {
                    InvocationError::new(
                        "action.invalid_arguments",
                        format!("Invalid {label} argument: {error}"),
                    )
                })?;
                validator(world, target)
            }),
        );
    }

    /// Registers how one object kind translates between the ID operators use and the UID that
    /// arguments store.
    ///
    /// The plugin that owns the objects registers it next to its target validator. `I` is the
    /// ID as operators write it: a number for most kinds. Kinds whose arguments already store
    /// the operator's ID, such as faders, need none.
    ///
    /// # Panics
    ///
    /// Panics when a translation is already registered for the kind.
    pub fn register_identifier_translation<I>(
        &mut self,
        kind: ActionObjectKind,
        resolve_uid: impl Fn(&World, I) -> Option<Uuid> + Send + Sync + 'static,
        resolve_id: impl Fn(&World, Uuid) -> Option<I> + Send + Sync + 'static,
    ) where
        I: Serialize + DeserializeOwned + 'static,
    {
        assert!(
            !self.target_identifier_translation.contains_key(&kind),
            "an identifier translation for {kind} is already registered"
        );
        self.target_identifier_translation.insert(
            kind,
            IdentifierTranslation {
                resolve_uid: Box::new(move |world, id| {
                    serde_json::from_value::<I>(id.clone()).map(|id| resolve_uid(world, id))
                }),
                resolve_id: Box::new(move |world, uid| {
                    resolve_id(world, uid).map(|id| serde_json::json!(id))
                }),
            },
        );
    }

    /// Turns a reference written with operator-facing IDs into one that can be stored or
    /// invoked, replacing each object's ID with its UID.
    ///
    /// Reports `<kind>.not_found` when no object has the ID, and `action.invalid_arguments`
    /// when an object argument is not an ID of its kind. Arguments of kinds without a
    /// translation, and actions without a registration, are left as they are for validation to
    /// judge.
    pub fn targets_from_ids(
        &self,
        world: &World,
        action: &ActionReference,
    ) -> Result<ActionReference, InvocationError> {
        self.map_targets(action, |parameter, kind, translation, id| {
            let uid = (translation.resolve_uid)(world, id).map_err(|error| {
                invalid_argument(
                    action,
                    parameter,
                    format!("expected the {kind}'s ID: {error}"),
                )
            })?;
            let uid = uid.ok_or_else(|| {
                let shown = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
                InvocationError::new(
                    format!("{kind}.not_found"),
                    format!("{} {shown} does not exist", parameter.label),
                )
                .with_details(serde_json::json!({ "parameter": parameter.name, "id": id }))
            })?;
            Ok(serde_json::json!(uid))
        })
    }

    /// Turns a stored reference into one written with the IDs operators currently know its
    /// objects by, for display.
    ///
    /// An object that no longer exists reads as null. The result converts back with
    /// [`Self::targets_from_ids`] while its objects exist.
    pub fn targets_to_ids(&self, world: &World, action: &ActionReference) -> ActionReference {
        self.map_targets(action, |_, _, translation, uid| {
            let id = serde_json::from_value::<Uuid>(uid.clone())
                .ok()
                .and_then(|uid| (translation.resolve_id)(world, uid));
            Ok(serde_json::json!(id))
        })
        .unwrap_or_else(|_| action.clone())
    }

    /// Replaces every present argument whose object kind has an identifier translation.
    fn map_targets(
        &self,
        action: &ActionReference,
        replace: impl Fn(
            &ActionParameter,
            &ActionObjectKind,
            &IdentifierTranslation,
            &serde_json::Value,
        ) -> Result<serde_json::Value, InvocationError>,
    ) -> Result<ActionReference, InvocationError> {
        let mut mapped = action.clone();
        let Some(descriptor) = self.get(&action.id) else {
            return Ok(mapped);
        };
        for parameter in &descriptor.parameters {
            let ActionParameterKind::Object(kind) = &parameter.kind else {
                continue;
            };
            let (Some(translation), Some(value)) = (
                self.target_identifier_translation.get(kind),
                argument(action, &parameter.name),
            ) else {
                continue;
            };
            mapped.arguments[&parameter.name] = replace(parameter, kind, translation, value)?;
        }
        Ok(mapped)
    }

    /// Checks, without side effects, that every object a reference addresses exists.
    ///
    /// Runs the validator registered for the object kind of each present object argument.
    /// Arguments of kinds without a validator, and client-hosted `ui.*` actions, are
    /// accepted. This is an on-demand check for stored bindings; live invocation resolves
    /// targets itself.
    pub fn validate_target(
        &self,
        world: &World,
        action: &ActionReference,
    ) -> Result<(), InvocationError> {
        if is_client_action(&action.id) {
            return Ok(());
        }
        let registered = self.registered(&action.id)?;
        for parameter in &registered.descriptor.parameters {
            let Some(value) = argument(action, &parameter.name) else {
                continue;
            };
            let ActionParameterKind::Object(kind) = &parameter.kind else {
                continue;
            };
            if let Some(validator) = self.target_validators.get(kind) {
                validator(world, value)?;
            }
        }
        Ok(())
    }

    /// Validates that a controller binding's behavior suits its action and control.
    ///
    /// The action must support the behavior, and every behavior other than Press needs a
    /// control that reports being released.
    pub fn validate_behavior(
        &self,
        action: &ActionReference,
        behavior: ControlBehavior,
        reports_release: bool,
    ) -> Result<(), InvocationError> {
        if !self.behaviors(&action.id).contains(&behavior) {
            let label = self
                .get(&action.id)
                .map_or(action.id.as_str(), |descriptor| descriptor.label.as_str());
            return Err(InvocationError::new(
                "action.behavior_unsupported",
                format!("'{label}' does not support the {behavior:?} behavior"),
            ));
        }
        if behavior.needs_release() && !reports_release {
            return Err(InvocationError::new(
                "action.release_unreported",
                format!("{behavior:?} needs a control that reports being released"),
            ));
        }
        Ok(())
    }

    /// Returns the input kind of a registered action, if any.
    ///
    /// Client-hosted `ui.*` actions are triggers.
    pub fn input_kind(&self, id: &ActionId) -> Option<ActionInputKind> {
        if is_client_action(id) {
            return Some(ActionInputKind::Trigger);
        }
        self.get(id).map(|descriptor| descriptor.input)
    }

    /// Looks up a registration or reports a structured missing-action failure.
    fn registered(&self, id: &ActionId) -> Result<&RegisteredAction, InvocationError> {
        self.actions.get(id).ok_or_else(|| {
            InvocationError::new(
                "action.not_registered",
                format!("Action '{}' is not registered", id.as_str()),
            )
            .with_details(serde_json::json!({ "action_id": id }))
        })
    }
}
