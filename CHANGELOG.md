# Changelog

## 0.1.0

2026-12-14

- Discounts: codes, automatic discounts and bulk codes, taking an amount, a percent, free shipping
  or buy X get Y off, on items by id or tag, with a minimum, a window, and limits in all and per
  customer. A discount can be disabled and enabled.
- Pricing to the cent: `Discount::price` and `Discount::apply` give each line's price, the best
  single code with the automatic discounts that combine with it, and each refused code with its reason.
- Redemption: `reserve_discounts`, `commit_discounts` and `release_discounts` on an order, a
  `discount:sweep` command for reservations that ran out, and `DiscountRedeemed` and
  `DiscountReleased` events through an outbox.
- Safe across servers: limits never overshoot on SQLite, PostgreSQL or MySQL.
- Testing helpers, and the `organization` feature for discounts per organization.
- Not in this version: gift cards, store credit, a price per currency, a cap on a percent, an
  amount off each item, the cheapest-item rule, customer segments and shipping rates other than free.
