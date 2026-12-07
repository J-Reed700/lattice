use std::marker::PhantomData;

use crate::application::services::model_contract::shown::{Drawn, Kind};

/// A kind that asks for the prefix `K` has. A scope that already named a `K`
/// cannot name this one, which is how a test makes naming fail.
pub struct ClashingWith<K>(PhantomData<fn() -> K>);

impl<K> ClashingWith<K> {
    pub fn new() -> Self {
        Self(PhantomData)
    }
}

impl<K> Default for ClashingWith<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Kind> Kind for ClashingWith<K> {
    const PREFIX: &'static str = K::PREFIX;
    const DRAWN: Drawn = Drawn::Name;
    type Ref = String;

    fn reference(&self) -> String {
        "clash".to_owned()
    }
}
