// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Whether agents may connect, and the tokens they connect with.
//!
//! Access is a host preference stored next to the external control preferences, never in a
//! showfile. Each token carries the scopes it grants, and the server checks every request's
//! bearer token against a shared copy of the current tokens.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use bevy_app::App;
use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_websocket::host_preferences::{
    LoadedPreferences, load_preferences, save_preferences,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Name of the host preference file holding agent access.
const PREFERENCES_FILE: &str = "agent-access.json";

/// What a token lets an agent do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(rename_all = "camelCase")]
pub enum AgentScope {
    /// Read the patch, playbacks, cues and other show state.
    Read,
    /// Fire actions such as clips, cues, masters and tempo, which change live output.
    Control,
    /// Change the programmer and record cues.
    Program,
    /// Patch fixtures and edit controller mappings.
    Patch,
}

impl AgentScope {
    /// Every scope, in the order settings list them.
    pub const ALL: [Self; 4] = [Self::Read, Self::Control, Self::Program, Self::Patch];

    /// Returns the name settings and tool errors use for the scope.
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Control => "control",
            Self::Program => "program",
            Self::Patch => "patch",
        }
    }

    /// Returns the scopes an agent needs to invoke actions in `category`.
    ///
    /// Playback categories need control and programmer categories need program. Actions that
    /// can run arbitrary work, such as macros, the command line and board buttons, and any
    /// category this list does not know, need every write scope.
    pub fn needed_for_action(category: &str) -> &'static [Self] {
        match category {
            "Clips" | "Faders" | "Masters" | "Tempo" | "Timeline" => &[Self::Control],
            "Programmer" | "Park" => &[Self::Program],
            _ => &[Self::Control, Self::Program, Self::Patch],
        }
    }
}

/// One token an agent presents as `Authorization: Bearer <token>`.
///
/// The secret is shown once, in the result of the command that creates the token, and never
/// stored: this computer keeps only its SHA-256 hash, so a copy of the preferences file can't
/// be used to connect. Clients see [`AgentTokenInfo`]. Secrets carry 256 random bits, so a
/// plain hash is enough to keep them from being recovered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToken {
    /// Stable identity used to revoke the token.
    #[serde(with = "nightfall::serde_uuid_simple")]
    pub id: Uuid,
    /// Name the user gave the token, such as the agent or computer that uses it.
    pub name: String,
    /// Hex SHA-256 hash of the secret the agent sends.
    pub secret_hash: String,
    /// What the token lets the agent do.
    pub scopes: Vec<AgentScope>,
}

impl AgentToken {
    /// Creates a token with a fresh identity and an unguessable secret, and returns it with
    /// the secret, which only the creator ever sees.
    fn generate(name: String, scopes: Vec<AgentScope>) -> (Self, String) {
        let mut scopes = scopes;
        scopes.sort();
        scopes.dedup();
        let secret = format!("nf_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let token = Self {
            id: Uuid::new_v4(),
            name,
            secret_hash: hash_secret(&secret),
            scopes,
        };
        (token, secret)
    }
}

/// Returns the hex SHA-256 hash a token's secret is stored and compared as.
fn hash_secret(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A token as clients list it: everything but the secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct AgentTokenInfo {
    /// Stable identity used to change or revoke the token.
    #[typeshare(serialized_as = "String")]
    #[serde(with = "nightfall::serde_uuid_simple")]
    pub id: Uuid,
    /// Name the user gave the token.
    pub name: String,
    /// What the token lets the agent do.
    pub scopes: Vec<AgentScope>,
}

impl From<&AgentToken> for AgentTokenInfo {
    /// Copies everything but the secret.
    fn from(token: &AgentToken) -> Self {
        Self {
            id: token.id,
            name: token.name.clone(),
            scopes: token.scopes.clone(),
        }
    }
}

/// Output of the command that creates a token: the secret, shown to the user once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct AgentTokenCreated {
    /// Secret the agent sends as its bearer token.
    pub token: String,
}

/// Host preferences for agent access, secrets included. Kept on this computer only.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, Resource)]
#[serde(default)]
pub struct AgentAccessSettings {
    /// Whether agents may connect at all.
    pub enabled: bool,
    /// Tokens agents connect with.
    pub tokens: Vec<AgentToken>,
}

/// Agent access preferences and where agents connect, as clients show them.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, Resource)]
#[typeshare::typeshare]
pub struct AgentAccessState {
    /// Whether this host serves the agent endpoint.
    pub available: bool,
    /// Whether agents may connect at all.
    pub enabled: bool,
    /// Tokens agents connect with, without their secrets.
    pub tokens: Vec<AgentTokenInfo>,
    /// Path of the MCP endpoint on the backend's HTTP server.
    pub endpoint_path: String,
    /// Why the preferences could not be read or saved, when they could not.
    pub error: Option<String>,
}

impl AgentAccessState {
    /// Refreshes what clients see from the preferences.
    fn show(&mut self, settings: &AgentAccessSettings) {
        self.enabled = settings.enabled;
        self.tokens = settings.tokens.iter().map(AgentTokenInfo::from).collect();
    }
}

/// Commands that change agent access.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
#[serde(deny_unknown_fields)]
pub enum AgentAccessCommand {
    /// Lets agents connect, or turns every agent away.
    SetEnabled {
        /// Whether agents may connect.
        enabled: bool,
    },
    /// Creates a token with a name and the scopes it grants.
    CreateToken {
        /// Name shown in settings, such as the agent that uses the token.
        name: String,
        /// What the token lets an agent do.
        scopes: Vec<AgentScope>,
    },
    /// Changes what an existing token lets an agent do.
    SetTokenScopes {
        /// Token to change.
        #[typeshare(serialized_as = "String")]
        #[serde(with = "nightfall::serde_uuid_simple")]
        id: Uuid,
        /// What the token lets an agent do from now on.
        scopes: Vec<AgentScope>,
    },
    /// Revokes a token, so agents using it are turned away.
    RevokeToken {
        /// Token to revoke.
        #[typeshare(serialized_as = "String")]
        #[serde(with = "nightfall::serde_uuid_simple")]
        id: Uuid,
    },
}

impl IngressCommand for AgentAccessCommand {}

/// Agent access messages sent to clients.
#[derive(Serialize)]
#[serde(tag = "type", content = "data")]
#[typeshare::typeshare]
enum AgentAccessWsMessage<'a> {
    /// Agent access preferences and the endpoint agents connect to.
    AgentAccessState(&'a AgentAccessState),
}

impl ResourceFeed for AgentAccessState {
    /// Publishes the agent access preferences.
    fn publish(&self, sink: &ClientEventSink) {
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &AgentAccessWsMessage::AgentAccessState(self),
        );
    }
}

/// The grant a valid token gives one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentGrant {
    /// Identity of the token, which keys the agent's own undo steps.
    pub token_id: Uuid,
    /// Name of the token, used to attribute the agent's commands.
    pub name: String,
    /// What the token lets the agent do.
    pub scopes: Vec<AgentScope>,
}

impl AgentGrant {
    /// Fails with an explanation unless the grant includes `scope`.
    pub fn require(&self, scope: AgentScope) -> Result<(), String> {
        self.require_all(&[scope])
    }

    /// Fails with an explanation naming every scope in `scopes` the token lacks.
    pub fn require_all(&self, scopes: &[AgentScope]) -> Result<(), String> {
        let missing: Vec<&str> = scopes
            .iter()
            .filter(|scope| !self.scopes.contains(scope))
            .map(|scope| scope.label())
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        Err(format!(
            "The token \"{}\" needs the {} scope. Ask the user to add it in Settings > External control > AI agents.",
            self.name,
            missing.join(" and ")
        ))
    }
}

/// Copy of the current agent access shared with the HTTP server, which checks tokens off the
/// engine thread.
#[derive(Clone, Default, Resource)]
pub struct SharedAgentAccess(Arc<RwLock<AgentAccessSettings>>);

impl SharedAgentAccess {
    /// Replaces the shared copy after the preferences change.
    fn replace(&self, settings: &AgentAccessSettings) {
        *self
            .0
            .write()
            .expect("agent access lock should not be poisoned") = settings.clone();
    }

    /// Returns the grant for a bearer token, or why the request is refused.
    pub fn authorize(&self, token: Option<&str>) -> Result<AgentGrant, AccessRefusal> {
        let settings = self
            .0
            .read()
            .expect("agent access lock should not be poisoned");
        if !settings.enabled {
            return Err(AccessRefusal::Disabled);
        }
        let presented = hash_secret(token.ok_or(AccessRefusal::MissingToken)?);
        settings
            .tokens
            .iter()
            .find(|candidate| {
                constant_time_eq(candidate.secret_hash.as_bytes(), presented.as_bytes())
            })
            .map(|found| AgentGrant {
                token_id: found.id,
                name: found.name.clone(),
                scopes: found.scopes.clone(),
            })
            .ok_or(AccessRefusal::UnknownToken)
    }
}

/// Why the agent endpoint turned a request away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessRefusal {
    /// Agent access is off.
    Disabled,
    /// The request had no bearer token.
    MissingToken,
    /// The bearer token is not one the user created, or it was revoked.
    UnknownToken,
}

impl AccessRefusal {
    /// Returns the message the agent sees.
    pub fn message(self) -> &'static str {
        match self {
            Self::Disabled => {
                "AI agent access is off. Turn it on in Nightfall under Settings > External control > AI agents."
            }
            Self::MissingToken => {
                "Send an agent token as `Authorization: Bearer <token>`. Create one in Nightfall under Settings > External control > AI agents."
            }
            Self::UnknownToken => "This agent token is not valid. It may have been revoked.",
        }
    }
}

/// Compares two secrets in time that depends only on their lengths.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

/// Where agent access is saved, or `None` when the host has no data directory.
#[derive(Clone, Resource)]
struct AgentAccessFile(Option<PathBuf>);

/// Loads saved agent access and registers its command and client feed.
pub(crate) fn build(app: &mut App, endpoint_path: &str) {
    let path = nightfall::nightfall_data_dir().map(|directory| directory.join(PREFERENCES_FILE));
    let (settings, error) = match path.as_deref().map(load_preferences::<AgentAccessSettings>) {
        Some(LoadedPreferences::Loaded(settings)) => (settings, None),
        Some(LoadedPreferences::Unreadable(error)) => (
            AgentAccessSettings::default(),
            Some(set_aside_unreadable(path.as_deref(), &error)),
        ),
        Some(LoadedPreferences::Missing) | None => (AgentAccessSettings::default(), None),
    };
    let shared = SharedAgentAccess::default();
    shared.replace(&settings);
    let mut state = AgentAccessState {
        available: true,
        endpoint_path: endpoint_path.to_string(),
        error,
        ..AgentAccessState::default()
    };
    state.show(&settings);
    app.insert_resource(state);
    app.insert_resource(settings);
    app.insert_resource(shared);
    app.insert_resource(AgentAccessFile(path));
    register_client_command::<AgentAccessCommand>(app, Undo::Skipped);
    app.add_systems(
        ApplyCommands,
        handle_agent_access_commands.in_set(EventHandling),
    );
    app.add_resource_feed::<AgentAccessState>();
}

/// Moves an unreadable preference file aside, so saving new preferences cannot overwrite the
/// tokens it may still hold, and explains what happened.
fn set_aside_unreadable(path: Option<&std::path::Path>, error: &impl std::fmt::Display) -> String {
    let Some(path) = path else {
        return format!("Could not read saved agent access: {error}");
    };
    let aside = path.with_extension("unreadable.json");
    match std::fs::rename(path, &aside) {
        Ok(()) => format!(
            "Could not read saved agent access ({error}). It was moved to {} and agents start with no tokens.",
            aside.display()
        ),
        Err(rename_error) => format!(
            "Could not read saved agent access ({error}), and could not move it aside: {rename_error}"
        ),
    }
}

/// Applies agent access commands, saves the result and shares it with the server.
///
/// A save that fails keeps the change for this session and reports the failure in the state
/// clients show, so the user learns the change will not survive a restart.
fn handle_agent_access_commands(
    mut commands: MessageReader<CommandEnvelope<AgentAccessCommand>>,
    mut settings: ResMut<AgentAccessSettings>,
    mut state: ResMut<AgentAccessState>,
    shared: Res<SharedAgentAccess>,
    file: Res<AgentAccessFile>,
    mut responder: CommandResponder,
) {
    for envelope in commands.read() {
        let result = apply(&mut settings, &envelope.command);
        let outcome = match result {
            Ok(created) => {
                shared.replace(&settings);
                state.show(&settings);
                state.error = file.0.as_deref().and_then(|path| {
                    save_preferences(path, &*settings)
                        .err()
                        .map(|error| format!("Could not save agent access: {error}"))
                });
                match created {
                    Some(token) => responder
                        .succeed_with_output(envelope.command_id, AgentTokenCreated { token }),
                    None => responder.succeed(envelope.command_id),
                }
            }
            Err(error) => responder.fail(envelope.command_id, error),
        };
        if let Err(error) = outcome {
            tracing::error!(
                command_id = %envelope.command_id,
                %error,
                "agent_access_command_completion_failed"
            );
        }
    }
}

/// Applies one command to the preferences, or explains why it cannot.
///
/// Returns the new secret when the command created a token.
fn apply(
    settings: &mut AgentAccessSettings,
    command: &AgentAccessCommand,
) -> Result<Option<String>, CommandError> {
    match command {
        AgentAccessCommand::SetEnabled { enabled } => settings.enabled = *enabled,
        AgentAccessCommand::CreateToken { name, scopes } => {
            let name = name.trim();
            if name.is_empty() {
                return Err(CommandError::new(
                    "agent_access.name_required",
                    "Give the token a name, such as the agent that will use it",
                ));
            }
            let (token, secret) = AgentToken::generate(name.to_string(), scopes.clone());
            settings.tokens.push(token);
            return Ok(Some(secret));
        }
        AgentAccessCommand::SetTokenScopes { id, scopes } => {
            let token = settings
                .tokens
                .iter_mut()
                .find(|token| token.id == *id)
                .ok_or_else(|| token_not_found(*id))?;
            let mut scopes = scopes.clone();
            scopes.sort();
            scopes.dedup();
            token.scopes = scopes;
        }
        AgentAccessCommand::RevokeToken { id } => {
            let before = settings.tokens.len();
            settings.tokens.retain(|token| token.id != *id);
            if settings.tokens.len() == before {
                return Err(token_not_found(*id));
            }
        }
    }
    Ok(None)
}

/// Builds the failure for a command naming a token that does not exist.
fn token_not_found(id: Uuid) -> CommandError {
    CommandError::new(
        "agent_access.token_not_found",
        format!("No agent token has the ID {id}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds shared access holding one token with the given scopes, and returns it with the
    /// token's secret.
    fn shared_with(enabled: bool, scopes: Vec<AgentScope>) -> (SharedAgentAccess, String) {
        let mut settings = AgentAccessSettings {
            enabled,
            tokens: Vec::new(),
        };
        let secret = apply(
            &mut settings,
            &AgentAccessCommand::CreateToken {
                name: "Claude".into(),
                scopes,
            },
        )
        .expect("token should be created")
        .expect("creating a token returns its secret");
        let shared = SharedAgentAccess::default();
        shared.replace(&settings);
        (shared, secret)
    }

    /// Verifies the saved settings keep only a hash of the secret, and that the hash alone
    /// is not accepted as a token.
    #[test]
    fn stores_only_secret_hashes() {
        let mut settings = AgentAccessSettings {
            enabled: true,
            tokens: Vec::new(),
        };
        let secret = apply(
            &mut settings,
            &AgentAccessCommand::CreateToken {
                name: "Claude".into(),
                scopes: vec![AgentScope::Read],
            },
        )
        .unwrap()
        .unwrap();
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(!saved.contains(&secret), "the secret must not be saved");
        let shared = SharedAgentAccess::default();
        shared.replace(&settings);
        assert!(shared.authorize(Some(&secret)).is_ok());
        assert_eq!(
            shared.authorize(Some(&settings.tokens[0].secret_hash)),
            Err(AccessRefusal::UnknownToken)
        );
    }

    /// Verifies only a known token is granted, with its scopes, and only while access is on.
    #[test]
    fn authorizes_known_tokens_while_enabled() {
        let (shared, token) = shared_with(true, vec![AgentScope::Read, AgentScope::Control]);
        let grant = shared
            .authorize(Some(&token))
            .expect("known token should be granted");
        assert_eq!(grant.name, "Claude");
        assert!(grant.require(AgentScope::Control).is_ok());
        assert!(grant.require(AgentScope::Patch).is_err());
        assert_eq!(
            shared.authorize(Some("nf_wrong")),
            Err(AccessRefusal::UnknownToken)
        );
        assert_eq!(shared.authorize(None), Err(AccessRefusal::MissingToken));

        let (disabled, token) = shared_with(false, vec![AgentScope::Read]);
        assert_eq!(
            disabled.authorize(Some(&token)),
            Err(AccessRefusal::Disabled)
        );
    }

    /// Verifies tokens get distinct secrets, need a name, and can be rescoped and revoked.
    #[test]
    fn manages_tokens() {
        let mut settings = AgentAccessSettings::default();
        let create = |name: &str| AgentAccessCommand::CreateToken {
            name: name.into(),
            scopes: vec![AgentScope::Read, AgentScope::Read],
        };
        apply(&mut settings, &create("One")).unwrap();
        apply(&mut settings, &create("Two")).unwrap();
        assert!(apply(&mut settings, &create("  ")).is_err());
        assert_ne!(
            settings.tokens[0].secret_hash,
            settings.tokens[1].secret_hash
        );
        assert_eq!(settings.tokens[0].scopes, vec![AgentScope::Read]);

        let id = settings.tokens[0].id;
        apply(
            &mut settings,
            &AgentAccessCommand::SetTokenScopes {
                id,
                scopes: vec![AgentScope::Patch, AgentScope::Read],
            },
        )
        .unwrap();
        assert_eq!(
            settings.tokens[0].scopes,
            vec![AgentScope::Read, AgentScope::Patch]
        );
        apply(&mut settings, &AgentAccessCommand::RevokeToken { id }).unwrap();
        assert_eq!(settings.tokens.len(), 1);
        assert!(apply(&mut settings, &AgentAccessCommand::RevokeToken { id }).is_err());
    }
}
