//! The slice methods the verified crates call.

use creusot_std::{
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
