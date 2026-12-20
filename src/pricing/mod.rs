//! Pricing: the basket the app hands over, and the itemised result, exact to the minor unit.

mod allocate;
mod apply;
mod basket;
mod result;

pub(crate) use allocate::split;
pub(crate) use basket::check_customer;
pub use basket::{Basket, Line};
pub use result::{Applied, LineDiscount, PricedLine, Pricing, Rejected};
