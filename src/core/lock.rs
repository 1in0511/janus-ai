use std::sync::{Mutex, MutexGuard, PoisonError};

/// A mutex taken whether or not a thread panicked while holding it. A request that
/// panics is caught and Janus goes on, so what it left behind is used as it is rather
/// than every later use, the window's own included, panicking in turn.
pub trait Lock<T: ?Sized> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Lock<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_mutex_a_panicking_thread_held_is_still_taken() {
        let shared = Arc::new(Mutex::new(vec![1]));
        let held = shared.clone();
        let _ = std::thread::spawn(move || {
            let mut values = held.lock().unwrap();
            values.push(2);
            panic!("while holding the lock");
        })
        .join();
        assert!(shared.is_poisoned());
        shared.locked().push(3);
        assert_eq!(*shared.locked(), [1, 2, 3]);
    }
}
