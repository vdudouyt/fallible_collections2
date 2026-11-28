/// Zero-Sized Type (ZST) used as the value type of the internal `BTreeMap` of
/// a [`BTreeSet`](super::set::BTreeSet).
///
/// This mirrors the standard library's `SetValZST`: a dedicated type keeps
/// `BTreeMap<T, ()>` (a user map) distinct from the set representation at the
/// type level. The standard library also uses specialization to tweak map
/// behaviour for this marker; this port only needs the marker itself, since
/// the set-specific helpers are ordinary inherent methods on the private
/// `BTreeMap<K, SetValZST>` impl.
#[derive(Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Clone, Default)]
pub(super) struct SetValZST;
