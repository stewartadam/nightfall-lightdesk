// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Types used in the compositor module.
use std::fmt::Display;
use std::time::Duration;

use bevy_ecs::component::Mutable;
use bevy_ecs::prelude::*;
use moonshine_kind::prelude::*;
use moonshine_kind::Any;
use nightfall::prelude::*;
use nightfall_dmx::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;
use web_time::Instant;

/// Marker component to track which object created a layer
#[derive(Clone, Component, Serialize, Deserialize)]
pub struct ObjectRefMarker(pub ObjectRef);

/// Marker component to indicate a layer is being released
#[derive(Clone, Component, SmartDefault)]
pub struct ReleaseMarker {
    /// Time when the release started
    #[default(_code = "Instant::now()")]
    pub start_time: Instant,
}

/// Source-local compositing context for one materialized compositor layer evaluation.
#[derive(Clone, Copy, Component, Debug, Default, PartialEq, Eq)]
pub struct LayerCompositingContext {
    /// Source-local elapsed position for assertion transitions in this layer.
    pub position: Duration,
    /// Source-local playback position where this layer began releasing.
    ///
    /// Transition-owned release anchors on `MaterializedTransition::release_position` are the
    /// canonical timing source for release fade evaluation. This layer-level anchor is retained as
    /// context for layer lifecycle systems and as a compatibility fallback for direct layer
    /// producers that have not stamped every transition with its own release anchor.
    pub released_at: Option<Duration>,
}

impl LayerCompositingContext {
    /// Returns source-local elapsed time since this layer began releasing.
    ///
    /// Prefer transition-owned anchors when evaluating parameter release fades. This helper is for
    /// layer-level lifecycle decisions and fallback contexts where no transition anchor is
    /// available.
    pub fn elapsed_since_release(&self) -> Option<Duration> {
        self.released_at
            .map(|released_at| self.position.saturating_sub(released_at))
    }
}

/// Compositor-facing identity for a fixture parameter.
///
/// The compositor only needs erased Moonshine instance identity for map keys.
/// Fixture crates can convert their typed parameter instances into this value
/// without requiring compositor core types to depend on fixture component
/// definitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParameterRef(Instance<Any>);

impl ParameterRef {
    /// Create a parameter reference from a Bevy entity.
    pub fn from_entity(entity: Entity) -> Self {
        Self(entity.into())
    }

    /// Create a parameter reference from an erased Moonshine instance.
    pub fn from_any_instance(instance: Instance<Any>) -> Self {
        Self(instance)
    }

    /// Return the Bevy entity backing this parameter reference.
    pub fn entity(self) -> Entity {
        self.0.entity()
    }

    /// Return the erased Moonshine instance backing this reference.
    pub fn any_instance(self) -> Instance<Any> {
        self.0
    }
}

impl<T: Component> From<Instance<T>> for ParameterRef {
    fn from(parameter: Instance<T>) -> Self {
        Self(parameter.cast_into_any())
    }
}

impl<T: Component> From<&Instance<T>> for ParameterRef {
    fn from(parameter: &Instance<T>) -> Self {
        Self(parameter.cast_into_any())
    }
}

impl<T: Component> From<InstanceRef<'_, T>> for ParameterRef {
    fn from(parameter: InstanceRef<'_, T>) -> Self {
        Self(parameter.instance().cast_into_any())
    }
}

impl<T: Component> From<&InstanceRef<'_, T>> for ParameterRef {
    fn from(parameter: &InstanceRef<'_, T>) -> Self {
        Self(parameter.instance().cast_into_any())
    }
}

impl<T: Component> From<InstanceMut<'_, T>> for ParameterRef {
    fn from(parameter: InstanceMut<'_, T>) -> Self {
        Self(parameter.instance().cast_into_any())
    }
}

impl From<ParameterRef> for Entity {
    fn from(parameter: ParameterRef) -> Self {
        parameter.entity()
    }
}

impl From<ParameterRef> for Instance<Any> {
    fn from(parameter: ParameterRef) -> Self {
        parameter.any_instance()
    }
}

impl From<&ParameterRef> for ParameterRef {
    fn from(parameter: &ParameterRef) -> Self {
        *parameter
    }
}

/// A contiguous range of parameter entity indices that is composited on its own.
///
/// Every compositor stage treats each parameter independently of the others, so compositing each
/// shard through the whole layer stack and joining the results gives the same values as
/// compositing every parameter at once. That lets shards run on separate threads.
///
/// Shards cover whole sparse pages of a [`ParameterMap`], so a shard visits its own entries
/// through the map's page index without scanning the entries of other shards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParameterShard {
    /// First sparse page of the shard.
    first_page: u32,
    /// Sparse page after the last page of the shard.
    end_page: u32,
    /// Number of shards in the split this shard belongs to, used for capacity hints.
    count: u32,
}

impl ParameterShard {
    /// The single shard that holds every parameter.
    pub const ALL: Self = Self {
        first_page: 0,
        end_page: u32::MAX,
        count: 1,
    };

    /// Splits the parameters of `parameters` into at most `count` shards of contiguous pages,
    /// holding about the same number of parameters each, that together cover every parameter.
    pub fn split<V>(parameters: &ParameterMap<V>, count: u32) -> Vec<Self> {
        let count = count.max(1);
        if count == 1 || parameters.is_empty() {
            return vec![Self::ALL];
        }
        let mut per_page = Vec::<u32>::new();
        for parameter in parameters.keys() {
            let page = ParameterMap::<V>::page_of(parameter.any_instance());
            if per_page.len() <= page {
                per_page.resize(page + 1, 0);
            }
            per_page[page] += 1;
        }
        // A shard closes on the page that reaches its share of the parameters. A page never splits,
        // so a page holding several shares closes only one shard and the split ends up with
        // fewer, never empty, shards.
        let total = parameters.len() as u64;
        let mut shards = Vec::with_capacity(count as usize);
        let mut first_page = 0;
        let mut seen = 0u64;
        for (page, page_count) in per_page.iter().enumerate() {
            if *page_count == 0 {
                continue;
            }
            seen += u64::from(*page_count);
            let boundary = total * (shards.len() as u64 + 1) / u64::from(count);
            if seen >= boundary && seen < total && shards.len() + 1 < count as usize {
                shards.push(Self {
                    first_page,
                    end_page: page as u32 + 1,
                    count,
                });
                first_page = page as u32 + 1;
            }
        }
        shards.push(Self {
            first_page,
            end_page: u32::MAX,
            count,
        });
        if shards.len() == 1 {
            return vec![Self::ALL];
        }
        let count = shards.len() as u32;
        for shard in &mut shards {
            shard.count = count;
        }
        shards
    }

    /// Returns whether this shard holds every parameter.
    pub fn is_all(self) -> bool {
        self.first_page == 0 && self.end_page == u32::MAX
    }

    /// Returns whether this is the first shard of its split, which reports per-layer warnings on
    /// behalf of all of them.
    pub fn is_first(self) -> bool {
        self.first_page == 0
    }

    /// Returns roughly how many of `len` parameters fall in this shard, for capacity hints.
    pub fn share_of(self, len: usize) -> usize {
        len.div_ceil(self.count as usize)
    }

    /// Returns whether `parameter` belongs to this shard.
    #[inline]
    pub fn contains(self, parameter: ParameterRef) -> bool {
        let page = ParameterMap::<()>::page_of(parameter.any_instance()) as u32;
        (self.first_page..self.end_page).contains(&page)
    }
}

/// Parameter behavior required by compositor math.
///
/// Implementations live with the component that owns parameter metadata and
/// state. The compositor only depends on this contract and `ParameterRef`
/// identity, not on fixture storage or fixture parameter component types.
pub trait CompositorParameter: Component<Mutability = Mutable> + Clone {
    /// Attribute controlled by this parameter.
    fn attribute(&self) -> &Attribute;

    /// Compositing behavior of this parameter, which does not depend on its current value.
    fn compositing_context(&self) -> ParameterCompositingContext;

    /// Current effective value in the parameter's logical range.
    fn current_value(&self) -> ParameterDmxValue;

    /// Set the current effective value used by compositor math.
    fn set_raw_value(&mut self, value: ParameterDmxValue);
}

/// Maps an absolute percentage onto a parameter's logical range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbsolutePercentScale {
    /// Minimum logical value, reached at 0% (unsigned) or -100% (signed).
    pub min: ParameterDmxValue,
    /// Width of the logical range.
    pub range: ParameterDmxValue,
    /// Whether percentages span -100% to 100% around the range's midpoint instead of 0% to 100%.
    pub signed: bool,
}

impl AbsolutePercentScale {
    /// Converts an absolute percentage into a logical value, clamping it to the scale's span.
    pub fn value(&self, percent: Percentage) -> ParameterDmxValue {
        if self.signed {
            let percent = percent.clamp((-1.0).into(), 1.0.into()).as_f32();
            self.min + self.range * ((percent + 1.0) / 2.0)
        } else {
            let percent = percent.clamp(0.0.into(), 1.0.into());
            self.min + self.range * percent.as_f32()
        }
    }
}

/// Compositing behavior of one parameter: everything the compositor reads from it besides its
/// current value.
///
/// It is small and `Copy` so a compositor pass can snapshot every parameter once and read the
/// snapshot per assertion, instead of fetching the full parameter component for each layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParameterCompositingContext {
    /// Value the parameter rests at when nothing asserts it.
    pub default_value: ParameterDmxValue,
    /// Minimum logical value, which releasing virtual intensities fade toward.
    pub logical_min: ParameterDmxValue,
    /// Whether same-priority layers merge highest-takes-precedence.
    pub uses_htp_merge: bool,
    /// Whether the parameter is a virtual intensity, which keeps asserting while it releases.
    pub is_virtual_intensity: bool,
    /// Conversion for absolute percentage values.
    pub absolute_percent: AbsolutePercentScale,
    /// Logical value per 100% of a relative percentage offset.
    pub relative_percent_range: ParameterDmxValue,
}

impl ParameterCompositingContext {
    /// Resolves an asserted value against an explicit current value, such as the value composited
    /// below the asserting layer.
    pub fn resolve_value_with_current(
        &self,
        value: &ParameterValue,
        current_value: ParameterDmxValue,
    ) -> ParameterDmxValue {
        match value {
            ParameterValue::Absolute { value } => *value,
            ParameterValue::AbsolutePercent { value } => self.absolute_percent.value(*value),
            ParameterValue::Relative { offset } => current_value + *offset,
            ParameterValue::RelativePercent { offset } => {
                current_value + self.relative_percent_range * offset.as_f32()
            }
        }
    }
}

/// Source of parameter compositing contexts for compositor stages.
///
/// A parameter query reads each parameter's component on every lookup, while a
/// [`ParameterCompositingContextTable`] answers from a snapshot taken once per compositor pass.
pub trait ParameterLookup {
    /// Returns the compositing context of a parameter, or `None` when it does not exist.
    fn parameter_compositing_context(
        &self,
        parameter: ParameterRef,
    ) -> Option<ParameterCompositingContext>;

    /// Returns the attribute of a parameter for trace output.
    fn parameter_attribute(&self, parameter: ParameterRef) -> Option<Attribute>;
}

impl<P: CompositorParameter> ParameterLookup for Query<'_, '_, InstanceMut<'_, P>> {
    /// Reads the compositing context from the parameter's component.
    fn parameter_compositing_context(
        &self,
        parameter: ParameterRef,
    ) -> Option<ParameterCompositingContext> {
        self.get(parameter.entity())
            .ok()
            .map(|parameter| parameter.compositing_context())
    }

    /// Reads the attribute from the parameter's component.
    fn parameter_attribute(&self, parameter: ParameterRef) -> Option<Attribute> {
        self.get(parameter.entity())
            .ok()
            .map(|parameter| parameter.attribute().clone())
    }
}

/// Compositing contexts of every parameter, snapshotted from a parameter query once per compositor
/// pass.
pub struct ParameterCompositingContextTable<'q, 'w, 's, 'a, P: CompositorParameter> {
    /// Compositing contexts keyed by parameter.
    contexts: ParameterMap<ParameterCompositingContext>,
    /// Query the snapshot was taken from, used only for trace output.
    parameters: &'q Query<'w, 's, InstanceMut<'a, P>>,
}

impl<'q, 'w, 's, 'a, P: CompositorParameter> ParameterCompositingContextTable<'q, 'w, 's, 'a, P> {
    /// Snapshots the compositing context of every parameter in the query.
    pub fn new(parameters: &'q Query<'w, 's, InstanceMut<'a, P>>) -> Self {
        let mut contexts = ParameterMap::new();
        contexts.extend(
            parameters
                .iter()
                .map(|parameter| (parameter.instance(), parameter.compositing_context())),
        );
        Self {
            contexts,
            parameters,
        }
    }
}

impl<P: CompositorParameter> ParameterCompositingContextTable<'_, '_, '_, '_, P> {
    /// Splits the snapshotted parameters into at most `count` shards of about equal size.
    pub fn shards(&self, count: u32) -> Vec<ParameterShard> {
        ParameterShard::split(&self.contexts, count)
    }
}

impl<P: CompositorParameter> ParameterLookup
    for ParameterCompositingContextTable<'_, '_, '_, '_, P>
{
    /// Reads the compositing context from the snapshot.
    fn parameter_compositing_context(
        &self,
        parameter: ParameterRef,
    ) -> Option<ParameterCompositingContext> {
        self.contexts.get(parameter).copied()
    }

    /// Reads the attribute from the parameter's component, since trace output is rare.
    fn parameter_attribute(&self, parameter: ParameterRef) -> Option<Attribute> {
        self.parameters.parameter_attribute(parameter)
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// Merge behavior for compositor parameter unit tests.
    #[derive(Clone, Copy)]
    pub(crate) enum TestMergeMode {
        /// Highest-takes-priority behavior.
        Htp,
        /// Latest-takes-priority behavior.
        Ltp,
    }

    /// Minimal parameter component for compositor unit tests.
    #[derive(Component, Clone)]
    pub(crate) struct TestParameter {
        /// Attribute controlled by this parameter.
        pub(crate) attribute: Attribute,
        /// Merge behavior used by this parameter.
        pub(crate) merge_mode: TestMergeMode,
        /// Current effective value.
        pub(crate) current_value: ParameterDmxValue,
        /// Default effective value.
        pub(crate) default_value: ParameterDmxValue,
        /// Minimum logical value.
        pub(crate) min: ParameterDmxValue,
        /// Maximum logical value.
        pub(crate) max: ParameterDmxValue,
    }

    impl TestParameter {
        /// Build a test parameter for the given merge behavior and attribute.
        pub(crate) fn new(merge_mode: TestMergeMode, attribute: Attribute) -> Self {
            Self {
                attribute,
                merge_mode,
                current_value: 0.0,
                default_value: 0.0,
                min: 0.0,
                max: 255.0,
            }
        }
    }

    impl CompositorParameter for TestParameter {
        fn attribute(&self) -> &Attribute {
            &self.attribute
        }

        fn compositing_context(&self) -> ParameterCompositingContext {
            ParameterCompositingContext {
                default_value: self.default_value,
                logical_min: self.min,
                uses_htp_merge: matches!(self.merge_mode, TestMergeMode::Htp),
                is_virtual_intensity: matches!(self.attribute, Attribute::VirtualIntensity),
                absolute_percent: AbsolutePercentScale {
                    min: self.min,
                    range: self.max - self.min,
                    signed: false,
                },
                relative_percent_range: self.max - self.min,
            }
        }

        fn current_value(&self) -> ParameterDmxValue {
            self.current_value
        }

        fn set_raw_value(&mut self, value: ParameterDmxValue) {
            self.current_value = value;
        }
    }
}

/// Number of entity index bits addressed by one sparse page of a [`ParameterMap`].
const PARAMETER_PAGE_BITS: u32 = 8;
/// Number of entity indices addressed by one sparse page of a [`ParameterMap`].
const PARAMETER_PAGE_LEN: usize = 1 << PARAMETER_PAGE_BITS;
/// Sparse page entry marking an entity index with no dense slot.
const EMPTY_PARAMETER_SLOT: u32 = u32::MAX;

/// Map keyed by erased fixture parameter instances.
///
/// Stored as a paged sparse set indexed by the parameter entity's index, so lookups are two array
/// reads instead of a hash probe. Values live contiguously in insertion order, except that removal
/// moves the last entry into the removed slot. A stale key whose entity index was reused by a newer
/// parameter is kept in a small overflow map, so the map never confuses two parameters.
#[derive(Clone)]
pub struct ParameterMap<V> {
    sparse: Vec<Option<Box<[u32; PARAMETER_PAGE_LEN]>>>,
    overflow: FxHashMap<Instance<Any>, u32>,
    dense: Vec<(Instance<Any>, V)>,
}

impl<V> ParameterMap<V> {
    /// Create an empty parameter map.
    pub fn new() -> Self {
        Self {
            sparse: Vec::new(),
            overflow: FxHashMap::default(),
            dense: Vec::new(),
        }
    }

    /// Create an empty parameter map with capacity for at least `capacity` entries.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            sparse: Vec::new(),
            overflow: FxHashMap::default(),
            dense: Vec::with_capacity(capacity),
        }
    }

    /// Reserve capacity for at least `additional` more parameter entries.
    pub fn reserve(&mut self, additional: usize) {
        self.dense.reserve(additional);
    }

    /// Removes every entry while keeping the allocated entry storage and sparse pages, so a map
    /// refilled every frame does not allocate again.
    ///
    /// Only the sparse slots of the entries held are reset, so clearing costs one write per entry
    /// rather than a sweep of every page.
    pub fn clear(&mut self) {
        for (instance, _) in &self.dense {
            let (page, offset) = Self::page_position(*instance);
            if let Some(Some(page)) = self.sparse.get_mut(page) {
                page[offset] = EMPTY_PARAMETER_SLOT;
            }
        }
        self.overflow.clear();
        self.dense.clear();
    }

    /// Number of parameter entries.
    pub fn len(&self) -> usize {
        self.dense.len()
    }

    /// Whether the map has no parameter entries.
    pub fn is_empty(&self) -> bool {
        self.dense.is_empty()
    }

    /// Returns the sparse page that holds an instance's entity index.
    fn page_of(instance: Instance<Any>) -> usize {
        Self::page_position(instance).0
    }

    /// Split an instance's entity index into its sparse page and the offset within that page.
    fn page_position(instance: Instance<Any>) -> (usize, usize) {
        let index = instance.entity().index_u32() as usize;
        (
            index >> PARAMETER_PAGE_BITS,
            index & (PARAMETER_PAGE_LEN - 1),
        )
    }

    /// Return the dense slot recorded in the sparse page for an instance's entity index, if any.
    ///
    /// The slot may belong to another generation of the same entity index.
    fn sparse_slot(&self, instance: Instance<Any>) -> Option<usize> {
        let (page, offset) = Self::page_position(instance);
        let slot = self.sparse.get(page)?.as_ref()?[offset];
        (slot != EMPTY_PARAMETER_SLOT).then_some(slot as usize)
    }

    /// Return the dense slot holding an instance's value, checking the overflow map when the sparse
    /// entry belongs to another generation of the same entity index.
    fn slot(&self, instance: Instance<Any>) -> Option<usize> {
        let slot = self.sparse_slot(instance)?;
        if self.dense[slot].0 == instance {
            Some(slot)
        } else {
            self.overflow.get(&instance).map(|slot| *slot as usize)
        }
    }

    /// Point an instance's index entry at a dense slot, in its sparse page or in the overflow map
    /// when the sparse entry is held by another generation of the same entity index.
    fn set_slot(&mut self, instance: Instance<Any>, slot: usize) {
        let slot = u32::try_from(slot).expect("parameter map exceeds u32 slots");
        if self
            .sparse_slot(instance)
            .is_some_and(|existing| self.dense[existing].0 != instance)
        {
            self.overflow.insert(instance, slot);
            return;
        }
        let (page, offset) = Self::page_position(instance);
        if self.sparse.len() <= page {
            self.sparse.resize_with(page + 1, || None);
        }
        self.sparse[page]
            .get_or_insert_with(|| Box::new([EMPTY_PARAMETER_SLOT; PARAMETER_PAGE_LEN]))[offset] =
            slot;
    }

    /// Clear an instance's index entry, promoting an overflow entry with the same entity index
    /// into the sparse page when the sparse entry itself is cleared.
    fn clear_slot(&mut self, instance: Instance<Any>) {
        if self.overflow.remove(&instance).is_some() {
            return;
        }
        let (page, offset) = Self::page_position(instance);
        let entity_index = instance.entity().index_u32();
        let promoted = self
            .overflow
            .iter()
            .find(|(other, _)| other.entity().index_u32() == entity_index)
            .map(|(other, slot)| (*other, *slot));
        let replacement = match promoted {
            Some((other, slot)) => {
                self.overflow.remove(&other);
                slot
            }
            None => EMPTY_PARAMETER_SLOT,
        };
        if let Some(Some(page)) = self.sparse.get_mut(page) {
            page[offset] = replacement;
        }
    }

    /// Insert a parameter value, returning the previous value when present.
    pub fn insert<P>(&mut self, parameter: P, value: V) -> Option<V>
    where
        P: Into<ParameterRef>,
    {
        let instance = parameter.into().any_instance();
        if let Some(slot) = self.slot(instance) {
            return Some(std::mem::replace(&mut self.dense[slot].1, value));
        }
        self.dense.push((instance, value));
        self.set_slot(instance, self.dense.len() - 1);
        None
    }

    /// Return the value for a parameter.
    pub fn get<P>(&self, parameter: P) -> Option<&V>
    where
        P: Into<ParameterRef>,
    {
        let slot = self.slot(parameter.into().any_instance())?;
        Some(&self.dense[slot].1)
    }

    /// Return the mutable value for a parameter.
    pub fn get_mut<P>(&mut self, parameter: P) -> Option<&mut V>
    where
        P: Into<ParameterRef>,
    {
        let slot = self.slot(parameter.into().any_instance())?;
        Some(&mut self.dense[slot].1)
    }

    /// Whether the map contains a parameter.
    pub fn contains_key<P>(&self, parameter: P) -> bool
    where
        P: Into<ParameterRef>,
    {
        self.slot(parameter.into().any_instance()).is_some()
    }

    /// Remove a parameter value, moving the last entry into its dense slot.
    pub fn remove<P>(&mut self, parameter: P) -> Option<V>
    where
        P: Into<ParameterRef>,
    {
        let instance = parameter.into().any_instance();
        let slot = self.slot(instance)?;
        self.clear_slot(instance);
        let (_, value) = self.dense.swap_remove(slot);
        if let Some((moved, _)) = self.dense.get(slot) {
            let moved = *moved;
            self.relocate_slot(moved, slot);
        }
        Some(value)
    }

    /// Repoint an existing instance's index entry, wherever it lives, at a new dense slot.
    fn relocate_slot(&mut self, instance: Instance<Any>, slot: usize) {
        let slot = u32::try_from(slot).expect("parameter map exceeds u32 slots");
        if let Some(overflow_slot) = self.overflow.get_mut(&instance) {
            *overflow_slot = slot;
            return;
        }
        let (page, offset) = Self::page_position(instance);
        if let Some(Some(page)) = self.sparse.get_mut(page) {
            page[offset] = slot;
        }
    }

    /// Iterate over parameter keys.
    pub fn keys(&self) -> impl Iterator<Item = ParameterRef> + '_ {
        self.dense
            .iter()
            .map(|(instance, _)| ParameterRef::from_any_instance(*instance))
    }

    /// Iterate over parameter values.
    pub fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.dense.iter().map(|(_, value)| value)
    }

    /// Iterate over mutable parameter values.
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> + '_ {
        self.dense.iter_mut().map(|(_, value)| value)
    }

    /// Iterate over parameter-value pairs.
    pub fn iter(&self) -> impl Iterator<Item = (ParameterRef, &V)> + '_ {
        self.dense
            .iter()
            .map(|(instance, value)| (ParameterRef::from_any_instance(*instance), value))
    }

    /// Calls `f` with each parameter-value pair of the parameters in `shard`.
    ///
    /// The whole map is visited in insertion order. A narrower shard walks the sparse pages it
    /// covers, in entity index order, so it never visits other shards' entries. Visiting through
    /// a callback keeps both walks as tight as a plain loop over the entries.
    #[inline]
    pub fn for_each_in_shard(&self, shard: ParameterShard, mut f: impl FnMut(ParameterRef, &V)) {
        if shard.is_all() {
            for (instance, value) in &self.dense {
                f(ParameterRef::from_any_instance(*instance), value);
            }
            return;
        }
        let mut visit = |slot: u32| {
            let (instance, value) = &self.dense[slot as usize];
            f(ParameterRef::from_any_instance(*instance), value);
        };
        let end = (shard.end_page as usize).min(self.sparse.len());
        let first = (shard.first_page as usize).min(end);
        for page in self.sparse[first..end].iter().flatten() {
            for slot in page.iter().copied() {
                if slot != EMPTY_PARAMETER_SLOT {
                    visit(slot);
                }
            }
        }
        for (instance, slot) in &self.overflow {
            if shard.contains(ParameterRef::from_any_instance(*instance)) {
                visit(*slot);
            }
        }
    }

    /// Returns a copy of the entries for the parameters in `shard`, so state composited over the
    /// whole map can be handed to a pass that works on one shard.
    pub fn restricted_to(&self, shard: ParameterShard) -> Self
    where
        V: Clone,
    {
        let mut restricted = Self::with_capacity(shard.share_of(self.len()));
        self.for_each_in_shard(shard, |parameter, value| {
            restricted.insert(parameter, value.clone());
        });
        restricted
    }

    /// Iterate over mutable parameter-value pairs.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (ParameterRef, &mut V)> + '_ {
        self.dense
            .iter_mut()
            .map(|(instance, value)| (ParameterRef::from_any_instance(*instance), value))
    }

    /// Extend this map with another parameter map.
    pub fn extend_map(&mut self, other: Self) {
        self.extend(
            other
                .dense
                .into_iter()
                .map(|(instance, value)| (ParameterRef::from_any_instance(instance), value)),
        );
    }
}

impl<V: std::fmt::Debug> std::fmt::Debug for ParameterMap<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.dense.iter().map(|(instance, value)| (instance, value)))
            .finish()
    }
}

impl<V: PartialEq> PartialEq for ParameterMap<V> {
    /// Compare maps by their entries, ignoring insertion order.
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self.dense.iter().all(|(instance, value)| {
                other.get(ParameterRef::from_any_instance(*instance)) == Some(value)
            })
    }
}

impl<V: Eq> Eq for ParameterMap<V> {}

impl<V> Default for ParameterMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V, P> Extend<(P, V)> for ParameterMap<V>
where
    P: Into<ParameterRef>,
{
    fn extend<T: IntoIterator<Item = (P, V)>>(&mut self, iter: T) {
        let iter = iter.into_iter();
        self.dense.reserve(iter.size_hint().0);
        for (parameter, value) in iter {
            self.insert(parameter, value);
        }
    }
}

/// A layer that has its transitions and relative offsets computed on top of its base layer
#[derive(Component, Default, Debug, Clone, PartialEq)]
pub struct ComputedLayer {
    /// Absolute parameter values
    pub absolute: ParameterMap<ParameterDmxValue>,
    /// Relative parameter values
    pub relative: ParameterMap<ParameterDmxValue>,
}

impl Display for ComputedLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Computed layer containing {} absolute and {} relative items:",
            self.absolute.len(),
            self.relative.len()
        )
    }
}

impl ComputedLayer {
    /// Create an empty computed layer with map capacity hints.
    pub fn with_capacity(absolute_capacity: usize, relative_capacity: usize) -> Self {
        Self {
            absolute: ParameterMap::with_capacity(absolute_capacity),
            relative: ParameterMap::with_capacity(relative_capacity),
        }
    }

    /// Returns a parameter's output value: its merged absolute value plus its summed relative
    /// offset.
    ///
    /// When no layer asserts an absolute value, the offset applies to `default_value`, so a
    /// relative assertion on its own moves the parameter away from its default rather than from
    /// zero. A parameter with no assertions at all outputs `default_value`.
    pub fn effective_value<P>(
        &self,
        param: P,
        default_value: ParameterDmxValue,
    ) -> ParameterDmxValue
    where
        P: Into<ParameterRef>,
    {
        let param = param.into();
        let absolute = self.absolute.get(param).copied().unwrap_or(default_value);
        let relative = self.relative.get(param).copied().unwrap_or_default();
        absolute + relative
    }

    /// Get all parameters that have values (absolute or relative)
    pub fn all_parameters(&self) -> impl Iterator<Item = ParameterRef> {
        let mut all_params: std::collections::HashSet<_> = self.absolute.keys().collect();
        all_params.extend(self.relative.keys());
        all_params.into_iter()
    }

    /// Moves every value of `other`, which holds a disjoint set of parameters, into this layer.
    pub fn absorb(&mut self, other: Self) {
        self.absolute.extend_map(other.absolute);
        self.relative.extend_map(other.relative);
    }

    /// Convert to effective values (absolute + relative)
    pub fn to_effective(&self) -> Self {
        let mut effective = self.clone();
        effective.relative.iter().for_each(|(param, value)| {
            let absolute = self.absolute.get(param).unwrap_or(&0.0);
            effective.absolute.insert(param, *absolute + *value);
        });
        effective
    }
}

/// Maps each parameter to the object that owns its asserted value, and that value.
///
/// Transitions are left out: attribution reports who asserts what, and the transition stage has
/// already applied the timing to the composited output.
pub type ParameterOwnershipMap = ParameterMap<(ObjectRef, ParameterValue)>;

/// A layer of parameter assertions with attribution for the object that set each value.
#[derive(Component, Default, Debug, Clone, PartialEq)]
pub struct AttributedAssertionsLayer {
    /// Absolute parameter values with ownership tracking
    pub absolute: ParameterOwnershipMap,
    /// Relative parameter values with ownership tracking
    pub relative: ParameterOwnershipMap,
}

impl Display for AttributedAssertionsLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "Attributed assertions layer containing {} absolute and {} relative items:",
            self.absolute.len(),
            self.relative.len()
        )
    }
}

impl AttributedAssertionsLayer {
    /// Create an empty attributed assertions layer with map capacity hints.
    pub fn with_capacity(absolute_capacity: usize, relative_capacity: usize) -> Self {
        Self {
            absolute: ParameterMap::with_capacity(absolute_capacity),
            relative: ParameterMap::with_capacity(relative_capacity),
        }
    }

    /// Moves every assertion of `other`, which holds a disjoint set of parameters, into this
    /// layer.
    pub fn absorb(&mut self, other: Self) {
        self.absolute.extend_map(other.absolute);
        self.relative.extend_map(other.relative);
    }
}

/// Resource to hold the final attributed assertions layer for the current frame.
#[derive(Resource, Default, Debug, Clone)]
pub struct FinalLayerAttributedAssertions(pub AttributedAssertionsLayer);

/// Resource to hold the computed output values from the most recent compositor pass.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct FinalLayerOutput(pub ComputedLayer);

/// Component to store the computed layer for a layer's composited output
#[derive(Component, Default, Debug, Clone)]
pub struct OutputLayer(pub ComputedLayer);

/// Layers the values for parameters that should be composited, after entity
/// materialization. This means that transitions, fades, and delays need to be
/// processed before parameters are inserted into a layer.
///
/// Higher priority layers are merged last.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Layer {
    /// Creator object reference (for debugging)
    pub creator: String,
    /// Priority of the layer (higher priority layers are merged last)
    pub priority: Priority,
    /// Time when this layer was activated (used for sorting layers with equal priority)
    pub activation_time: Instant,
    /// Relative parameter values with optional transitions
    pub relative: ParameterMap<(ParameterValue, Option<MaterializedTransition>)>,
    /// Absolute parameter values with optional transitions
    pub absolute: ParameterMap<(ParameterValue, Option<MaterializedTransition>)>,
    /// Parameter values that are still transitioning after layer-internal preprocessing.
    pub transitioning: ParameterMap<bool>,
}

impl Layer {
    /// Create a new layer with the given creator and priority
    pub fn new(creator: String, priority: Priority) -> Self {
        Self {
            creator,
            priority,
            activation_time: Instant::now(),
            relative: Default::default(),
            absolute: Default::default(),
            transitioning: Default::default(),
        }
    }

    /// Create a new layer with map capacity hints for authored parameter values.
    pub fn with_capacity(
        creator: String,
        priority: Priority,
        absolute_capacity: usize,
        relative_capacity: usize,
    ) -> Self {
        Self {
            creator,
            priority,
            activation_time: Instant::now(),
            relative: ParameterMap::with_capacity(relative_capacity),
            absolute: ParameterMap::with_capacity(absolute_capacity),
            transitioning: ParameterMap::with_capacity(absolute_capacity + relative_capacity),
        }
    }

    /// Empties the layer and stamps it as [`Layer::new`] would, keeping the storage of its maps so
    /// a producer that rebuilds its layer every frame does not allocate it again.
    pub fn reset(&mut self, creator: String, priority: Priority) {
        self.creator = creator;
        self.priority = priority;
        self.activation_time = Instant::now();
        self.absolute.clear();
        self.relative.clear();
        self.transitioning.clear();
    }

    /// Merges another layer onto existing values, overriding existing parameters.
    pub fn squash(&mut self, upper_layer: Layer) {
        self.absolute.reserve(upper_layer.absolute.len());
        self.relative.reserve(upper_layer.relative.len());
        self.transitioning.reserve(upper_layer.transitioning.len());
        self.absolute.extend_map(upper_layer.absolute);
        self.relative.extend_map(upper_layer.relative);
        self.transitioning.extend_map(upper_layer.transitioning);
    }

    /// Returns whether any parameter assertion in this layer has transition timing.
    pub fn has_transitions(&self) -> bool {
        self.absolute
            .iter()
            .any(|(_, (_, transition))| transition.is_some())
            || self
                .relative
                .iter()
                .any(|(_, (_, transition))| transition.is_some())
    }
}

impl Display for Layer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Layer for {} with priority {} containing {} absolute and {} relative items",
            self.creator.clone(),
            self.priority,
            self.absolute.len(),
            self.relative.len()
        )
    }
}

#[cfg(test)]
mod parameter_map_tests {
    use super::*;

    /// Builds two parameters with the same entity index and different generations, as when a
    /// despawned parameter's index is reused by a newer one.
    fn parameters_sharing_entity_index() -> (ParameterRef, ParameterRef) {
        let stale = Entity::from_raw_u32(7).expect("valid entity index");
        let fresh =
            Entity::from_index_and_generation(stale.index(), stale.generation().after_versions(1));
        (
            ParameterRef::from_entity(stale),
            ParameterRef::from_entity(fresh),
        )
    }

    /// Removing an entry moves the last entry into its slot, and both lookups stay correct.
    #[test]
    fn remove_keeps_moved_entry_reachable() {
        let mut world = World::new();
        let parameters: Vec<_> = (0..4)
            .map(|_| ParameterRef::from_entity(world.spawn_empty().id()))
            .collect();
        let mut map = ParameterMap::new();
        for (value, parameter) in parameters.iter().enumerate() {
            map.insert(*parameter, value);
        }

        assert_eq!(map.remove(parameters[1]), Some(1));

        assert_eq!(map.len(), 3);
        assert_eq!(map.get(parameters[1]), None);
        assert_eq!(map.get(parameters[0]), Some(&0));
        assert_eq!(map.get(parameters[2]), Some(&2));
        assert_eq!(map.get(parameters[3]), Some(&3));
        assert_eq!(map.insert(parameters[3], 30), Some(3));
        assert_eq!(map.get(parameters[3]), Some(&30));
    }

    /// Clearing empties the map, including entries held in the overflow map, keeps the entry
    /// storage, and leaves no stale slot behind for the next fill.
    #[test]
    fn clear_empties_map_and_keeps_capacity() {
        let mut world = World::new();
        let parameters: Vec<_> = (0..4)
            .map(|_| ParameterRef::from_entity(world.spawn_empty().id()))
            .collect();
        let (stale, fresh) = parameters_sharing_entity_index();
        let mut map = ParameterMap::new();
        for (value, parameter) in parameters.iter().chain([&stale, &fresh]).enumerate() {
            map.insert(*parameter, value);
        }
        let capacity = map.dense.capacity();

        map.clear();

        assert!(map.is_empty());
        assert_eq!(map.dense.capacity(), capacity);
        for parameter in parameters.iter().chain([&stale, &fresh]) {
            assert!(!map.contains_key(*parameter));
        }
        map.insert(fresh, 10);
        map.insert(parameters[2], 12);
        assert_eq!(map.get(fresh), Some(&10));
        assert_eq!(map.get(parameters[2]), Some(&12));
        assert_eq!(map.get(stale), None);
        assert_eq!(map.len(), 2);
    }

    /// Resetting a layer empties all three maps and restamps it like a new layer.
    #[test]
    fn layer_reset_empties_maps_and_restamps() {
        let mut world = World::new();
        let parameter = ParameterRef::from_entity(world.spawn_empty().id());
        let mut layer = Layer::new("old".to_owned(), Priority(1));
        let created_at = layer.activation_time;
        layer
            .absolute
            .insert(parameter, (ParameterValue::Absolute { value: 1.0 }, None));
        layer
            .relative
            .insert(parameter, (ParameterValue::Relative { offset: 1.0 }, None));
        layer.transitioning.insert(parameter, true);

        layer.reset("new".to_owned(), Priority(2));

        assert_eq!(layer.creator, "new");
        assert_eq!(layer.priority, Priority(2));
        assert!(layer.activation_time >= created_at);
        assert!(layer.absolute.is_empty());
        assert!(layer.relative.is_empty());
        assert!(layer.transitioning.is_empty());
    }

    /// Two generations of one entity index are separate keys, and removing either keeps the other.
    #[test]
    fn entity_index_generations_are_distinct_keys() {
        let (stale, fresh) = parameters_sharing_entity_index();

        for remove_stale_first in [true, false] {
            let mut map = ParameterMap::new();
            map.insert(stale, "stale");
            map.insert(fresh, "fresh");
            assert_eq!(map.get(stale), Some(&"stale"));
            assert_eq!(map.get(fresh), Some(&"fresh"));

            let (removed, kept, kept_value) = if remove_stale_first {
                (stale, fresh, "fresh")
            } else {
                (fresh, stale, "stale")
            };
            assert!(map.remove(removed).is_some());
            assert!(!map.contains_key(removed));
            assert_eq!(map.get(kept), Some(&kept_value));

            map.insert(removed, "again");
            assert_eq!(map.get(removed), Some(&"again"));
            assert_eq!(map.get(kept), Some(&kept_value));
        }
    }

    /// Maps holding the same entries compare equal regardless of insertion order.
    #[test]
    fn equality_ignores_insertion_order() {
        let mut world = World::new();
        let first = ParameterRef::from_entity(world.spawn_empty().id());
        let second = ParameterRef::from_entity(world.spawn_empty().id());

        let forward: ParameterMap<u8> = [(first, 1), (second, 2)].into_iter().collect_map();
        let backward: ParameterMap<u8> = [(second, 2), (first, 1)].into_iter().collect_map();
        let different: ParameterMap<u8> = [(second, 3), (first, 1)].into_iter().collect_map();

        assert_eq!(forward, backward);
        assert_ne!(forward, different);
    }

    /// Builds a map over `count` freshly spawned parameters, which fill sparse pages in order.
    fn spawned_parameter_map(world: &mut World, count: usize) -> ParameterMap<()> {
        (0..count)
            .map(|_| (ParameterRef::from_entity(world.spawn_empty().id()), ()))
            .collect_map()
    }

    /// A split covers every parameter exactly once, never yields an empty shard, and falls back
    /// to the whole map when the parameters fit on fewer pages than requested shards.
    #[test]
    fn split_covers_every_parameter_without_empty_shards() {
        let mut world = World::new();
        let one_page = spawned_parameter_map(&mut world, 200);
        assert_eq!(
            ParameterShard::split(&one_page, 8),
            vec![ParameterShard::ALL]
        );

        let mut world = World::new();
        let parameters = spawned_parameter_map(&mut world, 1_000);
        for count in [2, 3, 4, 8] {
            let shards = ParameterShard::split(&parameters, count);
            assert!(shards.len() > 1 && shards.len() <= count as usize);
            let mut covered = 0;
            for shard in &shards {
                let mut in_shard = 0;
                parameters.for_each_in_shard(*shard, |parameter, ()| {
                    assert!(shard.contains(parameter));
                    in_shard += 1;
                });
                assert!(in_shard > 0, "{shard:?} of {count} is empty");
                assert_eq!(parameters.restricted_to(*shard).len(), in_shard);
                covered += in_shard;
            }
            assert_eq!(covered, parameters.len());
        }
    }

    /// Collects parameter-value pairs into a parameter map for tests.
    trait CollectMap<V> {
        /// Builds a parameter map from the iterator's pairs.
        fn collect_map(self) -> ParameterMap<V>;
    }

    impl<V, I: Iterator<Item = (ParameterRef, V)>> CollectMap<V> for I {
        fn collect_map(self) -> ParameterMap<V> {
            let mut map = ParameterMap::new();
            map.extend(self);
            map
        }
    }
}
