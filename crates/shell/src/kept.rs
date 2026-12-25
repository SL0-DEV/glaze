//! One of `glaze_config`'s files that several programs change, as the shell keeps it: read once,
//! and again when it changed.

use std::cell::{Cell, RefCell};

use anyhow::Result;

pub struct Kept<T> {
    value: RefCell<Option<T>>,
    revision: Cell<u64>,
    name: &'static str,
    load: fn() -> Result<T>,
}

impl<T: Clone + Default> Kept<T> {
    pub const fn new(name: &'static str, load: fn() -> Result<T>) -> Self {
        Self { value: RefCell::new(None), revision: Cell::new(0), name, load }
    }

    /// Goes up with every change.
    pub fn revision(&self) -> u64 {
        self.revision.get()
    }

    /// As it was last read. One that can't be read counts as empty, and is not written over.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(self.value.borrow_mut().get_or_insert_with(|| {
            // Tests start with an empty one and keep it in memory.
            if cfg!(test) {
                return T::default();
            }
            (self.load)().inspect_err(|e| log::warn!("{}: {e:#}", self.name)).unwrap_or_default()
        }))
    }

    /// Its file changed.
    pub fn reload(&self) {
        self.set(None);
    }

    /// Changes it for everyone, with the function that does it on the disk.
    pub fn change<F, R>(&self, change: F, on_disk: impl FnOnce(F) -> Result<(T, R)>) -> Result<R, String>
    where
        F: FnOnce(&mut T) -> Result<R>,
    {
        let done = if cfg!(test) {
            let mut value = self.with(T::clone);
            change(&mut value).map(|done| (value, done))
        } else {
            on_disk(change)
        };
        let (value, done) = done.map_err(|e| format!("{e:#}"))?;
        self.set(Some(value));
        Ok(done)
    }

    fn set(&self, value: Option<T>) {
        self.value.replace(value);
        self.revision.update(|revision| revision + 1);
    }
}
