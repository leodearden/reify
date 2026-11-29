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
