use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

/// Reserve the same write/launch slot used by Minecraft startup. The reservation
/// is released on errors and early returns as well as successful completion.
pub struct MutationGuard(Arc<AtomicBool>);
impl MutationGuard {
    pub fn acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false,true,Ordering::SeqCst,Ordering::SeqCst).ok().map(|_|Self(Arc::clone(flag)))
    }
}
impl Drop for MutationGuard {fn drop(&mut self){self.0.store(false,Ordering::SeqCst);}}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn game_start_and_mod_replacement_cannot_overlap() {
        let flag=Arc::new(AtomicBool::new(false));let operation=MutationGuard::acquire(&flag).unwrap();
        assert!(MutationGuard::acquire(&flag).is_none());drop(operation);assert!(MutationGuard::acquire(&flag).is_some());
    }
}
