#[cfg(test)]
mod tests {
    use super::{Unbuilt, census};
    use crate::test_support::{compiled, member_unit};

    const SOURCE: &str = "structure def Plate { param t : Length = 1mm }\n\
                          fn twice(x : Length) -> Length { x * 2 }\n\
                          structure def A { param t : Length = 1mm  sub s : Plate  \
                          let c = Plate()  \
                          let f = twice(t)  \
                          let k = constrained(t)  \
                          let pd = partially_determined(t)  \
                          let u = undetermined(t)  \
                          let plain = t * 2 + 1mm  \
                          let d = if determined(self.s.t) then t else 0mm }\n";

    fn census_of(member: &str) -> Option<Unbuilt> {
        let definitions = compiled(SOURCE);
        census(&member_unit(&definitions, "A", member).tree)
    }

    #[test]
    fn making_an_instance_is_not_built() {
        assert_eq!(census_of("c"), Some(Unbuilt::MakingAnInstance));
    }

    #[test]
    fn a_user_function_is_not_built() {
        assert_eq!(census_of("f"), Some(Unbuilt::UserFunction));
    }

    #[test]
    fn the_state_tests_but_determined_are_not_built() {
        for member in ["k", "pd", "u"] {
            assert_eq!(census_of(member), Some(Unbuilt::StateTest), "`{member}`");
        }
    }

    #[test]
    fn arithmetic_and_determined_are_built() {
        assert_eq!(census_of("plain"), None);
        assert_eq!(census_of("d"), None);
    }
}
