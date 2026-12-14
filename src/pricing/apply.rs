//! Step 3 (rules and pricing) writes this file: `Discount::price(impl Into<Basket>)` and
//! `Discount::apply(code, impl Into<Basket>)`, choosing and applying the discounts with
//! `crate::rules`, [`Pricing::of`](super::Pricing) and `Pricing::take`, and
//! [`split`](super::split). See `docs/api-sketch.md`, "Pricing".
