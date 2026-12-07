//! The integer methods the verified crates call.
//!
//! No test runs these methods. Each contract restates the standard
//! library's documentation of the method.

use creusot_std::macros::{
    ensures,
    extern_spec,
    requires,
};
use std::num::TryFromIntError;

extern_spec! {
    impl i128 {
        #[requires(rhs@ != 0)]
        #[requires(!(self@ == i128::MIN@ && rhs@ == -1))]
        #[ensures(result@ == self@.div_euclid(rhs@))]
        fn div_euclid(self, rhs: i128) -> i128;
    }

    impl TryFrom<i128> for i64 {
        #[ensures(match result {
            Ok(narrowed) => narrowed@ == value@,
            Err(_) => value@ < i64::MIN@ || i64::MAX@ < value@,
        })]
        fn try_from(value: i128) -> Result<i64, TryFromIntError>;
    }
}
