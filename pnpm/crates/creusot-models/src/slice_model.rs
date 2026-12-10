//! The slice methods the verified crates call.

use creusot_std::{
    logic::OrdLogic,
    macros::{
        ensures,
        extern_spec,
    },
    model::DeepModel,
};

extern_spec! {
    impl<Element> [Element] {
        #[ensures(result == exists<index> 0 <= index && index < self@.len()
            && self.deep_model()[index] == value.deep_model())]
        fn contains(&self, value: &Element) -> bool
            where Element: PartialEq + DeepModel;
    }
}

extern_spec! {
    impl<Element> [Element] {
        #[ensures((^self)@.permutation_of(self@))]
        #[ensures(forall<earlier, later> 0 <= earlier && earlier <= later && later < (^self)@.len()
            ==> (^self)@[earlier].deep_model() <= (^self)@[later].deep_model())]
        fn sort(&mut self)
            where Element: Ord + DeepModel, Element::DeepModelTy: OrdLogic;
    }
}
