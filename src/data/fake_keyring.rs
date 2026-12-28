// SPDX-License-Identifier: GPL-3.0-only
//! A keyring for unit tests: they never touch the real one. One per thread.

use super::guard::Secret;
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Default)]
pub struct Fake {
    pub items: HashMap<String, Vec<u8>>,
    /// It doesn't answer.
    pub silent: bool,
    pub writes: u32,
}

thread_local! { static FAKE: RefCell<Fake> = RefCell::default(); }

pub fn with<T>(f: impl FnOnce(&mut Fake) -> T) -> T {
    FAKE.with(|k| f(&mut k.borrow_mut()))
}

pub fn ask(kind: &str, whose: &str, what: Secret) -> Result<Option<Vec<u8>>, ()> {
    let key = format!("{kind} {whose}");
    with(|k| {
        if k.silent {
            return Err(());
        }
        if !matches!(what, Secret::Get | Secret::GetKey) {
            k.writes += 1;
        }
        match what {
            Secret::Get | Secret::GetKey => return Ok(k.items.get(&key).cloned()),
            Secret::Put { value, .. } => drop(k.items.insert(key, value)),
            Secret::PutNew { value, .. } => drop(k.items.entry(key).or_insert(value)),
            Secret::Delete => drop(k.items.remove(&key)),
        }
        Ok(None)
    })
}
