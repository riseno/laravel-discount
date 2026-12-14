//! `discount:sweep`, which expires the reservations whose time is up through
//! `Discount::sweep()`, scheduled every minute on every server: it's safe on all of them at once.

use laravel::console::{Console, clap};
use laravel::container::Registrar;

use crate::Discount;

/// Expire the reservations whose time is up, and give their uses back.
#[derive(clap::Parser)]
#[command(name = "discount:sweep")]
pub(crate) struct Sweep;

#[laravel::console::command]
impl Sweep {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let expired = Discount::sweep().await?;
        console.info(format!("Expired {expired} reservations."));
        Ok(())
    }
}

/// Register the command and schedule it every minute.
pub(crate) fn register(app: &mut Registrar) {
    app.commands().add::<Sweep>();
    app.schedule().command("discount:sweep").every_minute();
}
