//! The [`Result`] methods that `creusot-std` leaves unspecified.

use creusot_std::{
    macros::{
        ensures,
        extern_spec,
        requires,
    },
    std::ops::FnOnceExt,
};

extern_spec! {
    impl<T, E> Result<T, E> {
        #[requires(match self {
            Ok(_) => true,
            Err(error) => op.precondition((error,)),
        })]
        #[ensures(match self {
            Ok(value) => result == Ok(value),
            Err(error) => exists<mapped> result == Err(mapped)
                && op.postcondition_once((error,), mapped),
        })]
        fn map_err<F, O: FnOnce(E) -> F>(self, op: O) -> Result<T, F>;
    }
}
