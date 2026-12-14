//! The package's console commands. Step 4 adds `discount:sweep` here, in `sweep.rs`, which runs
//! `Discount::sweep()` and is scheduled every minute.

use laravel::container::Registrar;

/// Register the commands and their schedule.
pub(crate) fn register(_app: &mut Registrar) {}
