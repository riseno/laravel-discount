# Changelog

## Unreleased

The first version, 0.1.0. The heading becomes `## 0.1.0` when it's released.

- Discounts: `Discount::code`, `Discount::automatic` and `Discount::bulk` (up to 10,000 single-use
  codes), taking an amount, a percent, free shipping, or buy X get Y off, with items by id or tag,
  a minimum subtotal or quantity, a window, and limits in all and per customer.
- Pricing to the cent: `Discount::price` and `Discount::apply`, with Shopify's classes and
  `combines_with`, the best single code with the automatic discounts that combine with it, and each
  refused code in `rejected` with its reason, `NothingOff` among them.
- Redemption: `reserve_discounts` at checkout by the database clock (15 minutes by default),
  `commit_discounts` when paid, `release_discounts`, and the `discount:sweep` command every minute.
- Events through a transactional outbox, at least once: `DiscountRedeemed` and `DiscountReleased`,
  with `Inbox::once` for listeners.
- Safe across servers: conditional updates, CHECKs on every count, locks in discount id order and
  one live redemption per order and discount, run by `tests/distributed.rs` with three servers on
  SQLite, PostgreSQL and MySQL.
- Hardened by a security review before the release: a reserve checks again that each code is its
  discount's and each discount is still in its window; one order's reserves, commits and releases
  take its row in the new `discount_sources` table, so they run one at a time; codes match exactly,
  not by the database's collation, in a few queries however many a basket has; a code before its
  `starts_at` is `CodeNotFound` (no `NotStarted`); bulk codes are 8 to 32 characters, 10 by
  default; a customer is 255 characters at most; and `NotInOrganization` leaves its discount's id
  out of the JSON.
- From a dogfood shop before the release: `discount.disable()` and `discount.enable()`, and
  `.disabled()` on the builder, refuse a discount's codes as `CodeNotFound` and stop an automatic
  one; `pricing.displaced()` names the codes `Discount::apply` pushed out; `Line::new` takes a
  quantity of any integer type, such as a cart's `u32`.
- Testing helpers: `testing::basket`, with tags or without, `expire`, `assert_uses` and
  `assert_redeemed`.
- The `organization` feature: discounts and codes per laravel-organization organization.
- Not in this version: gift cards, store credit, a price per currency, a cap on a percent, an
  amount off each item, the cheapest-item rule, customer segments and shipping rates other than
  free. Mass updates skip the counts.
