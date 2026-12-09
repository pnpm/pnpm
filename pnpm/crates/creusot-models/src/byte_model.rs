//! The byte methods the verified crates call.

use creusot_std::macros::{
    ensures,
    extern_spec,
};

extern_spec! {
    impl u8 {
        #[ensures(result == (48 <= (*self)@ && (*self)@ <= 57))]
        fn is_ascii_digit(&self) -> bool;
    }
}
