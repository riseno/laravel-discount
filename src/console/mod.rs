//! The package's console commands: `discount:sweep`, which runs `Discount::sweep()` and is
//! scheduled every minute.

use laravel::container::Registrar;

mod sweep;

/// Register the commands and their schedule.
pub(crate) fn register(app: &mut Registrar) {
    sweep::register(app);
}
