//! The kinds of question an evaluator can ask about realized geometry.
//!
//! A value that depends on realized geometry (a feature's datum, a selector's
//! geometry list) cannot be computed by the kernel-free evaluator alone. The
//! evaluator names what it needs with a [`RealizedQueryKind`] and asks the
//! realized world, when one is attached, to answer it.

/// A datum member a realized feature carries: `feature.axis`, `.plane`,
/// `.point` or `.dir`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatumMember {
    Axis,
    Plane,
    Point,
    Dir,
}

impl DatumMember {
    pub const ALL: [DatumMember; 4] = [
        DatumMember::Axis,
        DatumMember::Plane,
        DatumMember::Point,
        DatumMember::Dir,
    ];

    /// The member a method name projects, or `None` when the name is not a
    /// datum member. The one place the four member names are spelled.
    pub fn from_method(name: &str) -> Option<Self> {
        DatumMember::ALL.into_iter().find(|m| m.as_str() == name)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            DatumMember::Axis => "axis",
            DatumMember::Plane => "plane",
            DatumMember::Point => "point",
            DatumMember::Dir => "dir",
        }
    }
}

/// What a selector is coerced to when its geometry is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectorCoercion {
    /// Every sub-handle the selector selects, as a `List<Geometry>`.
    List,
    /// The selector's one sub-handle (`single(selector)`).
    Single,
    /// The selector's sub-handle at this position (`selector[i]`).
    Index(usize),
}

/// What an evaluator asks the realized world to compute.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RealizedQueryKind {
    /// The named datum of the realized feature the receiver denotes.
    FeatureDatum(DatumMember),
    /// The geometry the selector selects on its realized target.
    SelectorGeometry(SelectorCoercion),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_method_maps_the_four_datum_member_names() {
        assert_eq!(DatumMember::from_method("axis"), Some(DatumMember::Axis));
        assert_eq!(DatumMember::from_method("plane"), Some(DatumMember::Plane));
        assert_eq!(DatumMember::from_method("point"), Some(DatumMember::Point));
        assert_eq!(DatumMember::from_method("dir"), Some(DatumMember::Dir));
    }

    #[test]
    fn from_method_rejects_every_other_name() {
        for name in ["normal", "origin", "x", ""] {
            assert_eq!(DatumMember::from_method(name), None, "{name:?}");
        }
    }

    #[test]
    fn as_str_round_trips_every_member() {
        for member in DatumMember::ALL {
            assert_eq!(DatumMember::from_method(member.as_str()), Some(member));
        }
    }
}
