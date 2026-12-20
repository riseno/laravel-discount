# laravel-discount reference

Every public type, method, error, event, setting, command and table. The [README](../README.md)
is the guide; this is the lookup.

- [Setup](#setup)
- [Discounts](#discounts)
- [Pricing](#pricing)
- [Redemption](#redemption)
- [Models](#models)
- [Events](#events)
- [Commands](#commands)
- [Organizations](#organizations)
- [Testing your app](#testing-your-app)
- [Errors](#errors)
- [Tables and settings](#tables-and-settings)
- [Testing the crate](#testing-the-crate)

`use laravel_discount::prelude::*;` brings in `Basket`, `Discount`, `DiscountClass`,
`DiscountCode`, `DiscountError`, `DiscountKind`, `DiscountMethod`, `DiscountServiceProvider`,
`Error`, `Item`, `Line`, `PendingDiscount`, `PendingReservation`, `Pricing`, `RedeemsDiscounts`,
`Redemption` and `RedemptionStatus`, with `laravel::time::ToSpan` (for `30.minutes()`) and
laravel-currency's `Currency`, `Money` and `Rounding`, so an app needs no laravel-currency of its
own; one that names it gives the version this uses, `"0.2"`. The events, `DiscountEvent`, `Inbox`,
`Outbox`, `DiscountConfig`, `ReleaseReason`, the pricing result types and the model value types
are at the crate root.

## Setup

| Item | Does |
| --- | --- |
| `DiscountServiceProvider::new()` | Registers the migrations, the `discount:sweep` command and its every-minute schedule, a one-second outbox tick, and JSON rendering of refusals. Checks the settings at boot. |
| `impl RedeemsDiscounts for Order {}` | Lets a model own redemptions. Its key must be `u64` or `i64` (`SourceKey` is sealed). |
| `order.redemptions()` | `db::Builder<Redemption>` of the order's `Reserved` and `Committed` redemptions. |
| `DiscountConfig { reserve_for }` | The settings, read at boot. See [Tables and settings](#tables-and-settings). |

## Discounts

| Item | Does |
| --- | --- |
| `Discount::code(code)` | A `PendingDiscount` for a code: trimmed, kept upper case, matched without case. 1 to 64 of `A-Z`, `0-9`, `-` and `_`. Its title is the code. |
| `Discount::automatic(title)` | A `PendingDiscount` with no code, applied to every basket it holds for. |
| `Discount::bulk(title, count)` | A `PendingDiscount` with `count` (1 to 10,000) single-use codes. |
| `.amount(Money)` | Takes an amount off, above zero, once per order, split across its lines. |
| `.percent(p)` | Takes a percent off: `10`, `"12.5"` or a `Decimal`, over 0 and up to 100. With `.buy(..).get(..)`, the percent off the units given. |
| `.free_shipping()` | Takes the shipping off: `pricing.free_shipping` is `true`. |
| `.buy(x, items)` / `.get(y, items)` | Buy X get Y: each `x` of the first items bought gives `y` of the second, free unless `.percent(..)` says. Both, or neither. |
| `.on(items)` | Only the lines `items` match. Default every line. Not with buy X get Y. |
| `.min_subtotal(Money)` | The least the lines it applies to cost, before any discount. Default none. |
| `.min_quantity(n)` | The fewest units of the lines it applies to. Default none. |
| `.starts_at(Timestamp)` / `.ends_at(Timestamp)` | The window, by the database's clock. Default from when it's made, and never ending. |
| `.disabled()` | Made switched off, until `discount.enable()`. A discount is on unless this says. |
| `.max_uses(n)` | Uses in all, reserved and committed. Default none. |
| `.max_uses_per_customer(n)` / `.once_per_customer()` | Uses per customer; `once_per_customer` is `max_uses_per_customer(1)`. A basket needs a customer. Default none. |
| `.title(text)` | 1 to 255 characters. Default the code. |
| `.combines_with(DiscountClass)` | Stacks with discounts of that class that name this one's. Repeatable. Default none. |
| `.prefix(text)` / `.length(n)` | A bulk discount's codes: the prefix, and 8 to 32 characters after it (10 unless it says, about 50 bits), 64 at most in all. |
| `.create()` | Checks every argument, then writes the discount, its items and its codes in one transaction. Or await the builder. |
| `Discount::find_by_code(code)` | `Option<Discount>` in the current organization, without case or the spaces around it, and nothing else: not the database collation's accents. |
| `discount.codes()` / `.items()` / `.redemptions()` | `HasMany` relations: `discount.codes().get().await?`. |
| `discount.combines_with(DiscountClass)` | Whether it stacks with that class. |
| `discount.disable()` / `discount.enable()` | Switches it off, or back on. Off, its codes are `CodeNotFound` at `price`, `apply` and reserve, and an automatic one doesn't apply and is `Expired` at reserve. A reservation made before still commits within its time. |
| `Item::id(id)` / `Item::tag(tag)` | A line by its id, or by one of its tags: exact, with case. `item.matches(&line)` checks one. |

Exactly one of `.amount`, `.percent`, `.free_shipping` and `.buy(..).get(..)` says what a discount
takes off, and it sets the class: an amount or a percent with `.on(..)`, and buy X get Y, are
`Product`; one without `.on(..)` is `Order`; free shipping is `Shipping`. Limits and quantities are
1 to 1,000,000,000. Before its `starts_at`, and while it's disabled, a code is `CodeNotFound`, as
one that doesn't exist. Deleting a discount deletes its codes, items and redemptions, with no event:
disable it or end it instead. A refusal is `Invalid`, naming the call; a code in use is `CodeTaken`.
Bulk codes are made from `23456789ABCDEFGHJKMNPQRSTUVWXYZ` in batches of 500; the ones that collide
are made again, for five rounds at most, then it's `CodeTaken` and nothing is written.

## Pricing

| Item | Does |
| --- | --- |
| `Basket::new(Currency)` | An empty basket. |
| `.line(Line)` | Adds a line. |
| `.customer(id)` | Who it's for, as any `Display`: for limits per customer. An id that stays theirs, such as `user.id`, of 255 characters at most. On MySQL, ids that differ only in case or accents are one customer. |
| `.code(code)` | Adds a code. Repeatable. |
| `.in_organization(&Organization)` | Feature `organization`: prices in that organization, for a guest. Default the current one. |
| `Line::new(id, quantity, unit)` | A line: quantity 1 to 1,000,000,000, as any integer type (`u32`, `u64`, `usize`, `i64`, ..), a unit price in the basket's currency, zero or more. |
| `.tags(tags)` | The line's tags, for `Item::tag`. |
| `Discount::price(basket)` | `Pricing` with the automatic discounts and the basket's codes. Never `Err` over a code: a refused one is in `.rejected`. |
| `Discount::apply(code, basket)` | `Discount::price` with one more code, and `Err` with its refusal when it doesn't apply. When it applies and pushes out codes the basket had, it's `Ok`, and `pricing.displaced()` names them: the ones that applied without `code` and don't with it, upper case, each in `rejected` with why (`DoesntCombine`). None when the basket had `code` already. |

Both take `impl Into<Basket>` (a `Basket`, a `&Basket`, or an app's type with `From`), refuse a
basket they can't price with `Invalid`, and read without writing: a use is only claimed by
reserving. They price any number of codes in a few queries, and say whether each exists: throttle
the route a customer types codes into, as `Throttle::per_minute(10)`.

| Type | Fields |
| --- | --- |
| `Pricing` | `subtotal`, `discount`, `total` (`subtotal - discount`), `free_shipping`, `lines: Vec<PricedLine>` (in the basket's order), `applied: Vec<Applied>` (in the order applied), `rejected: Vec<Rejected>`, `customer`, and `displaced()`: the codes `apply` pushed out (empty from `price`), in the JSON as `displaced`. `Serialize` only. |
| `PricedLine` | `id`, `quantity`, `unit`, `subtotal`, `discount`, `total`, `discounts: Vec<LineDiscount>` |
| `LineDiscount` | `discount_id`, `amount` |
| `Applied` | `discount_id`, `code`, `code_id`, `title`, `kind`, `class`, `amount` |
| `Rejected` | `code`, `error: Error`. JSON: the error's body with `code`. |

Every discount that holds is a candidate, taken largest saving first (a tie goes to the automatic
one, then the lower id). The saving is what it takes off the basket alone, at full price, before any
other discount, so a percent of the whole basket can come before an amount that would take as much
of what the others leave. Each joins only if it combines with every one taken before it, both ways;
a code left out is `DoesntCombine`. Free shipping saves 0. The chosen apply `Product`, then `Order`,
then `Shipping`, each of what the earlier ones left. A percent is of its lines' total, rounded down;
a discount is split across its lines in proportion, largest remainder first. A code that takes
nothing off is `NothingOff`, and an automatic one that takes nothing off is left out.

## Redemption

| Item | Does |
| --- | --- |
| `order.reserve_discounts(&pricing)` | A `PendingReservation`; awaited, the order's live `Vec<Redemption>`. Claims each applied discount's use, its code's and its customer's, in one transaction. Again, it sets what the order has, and lets go of an expired one the pricing no longer has. Give it the `Pricing` as `price` returned it: it trusts the amounts, and checks each window, limit and code again. |
| `.expires_in(duration)` | How long it lasts: 1 second to 30 days, as `30.minutes()`. Default `reserve_for`. |
| `order.commit_discounts()` | Commits every reservation, or none: `ReservationExpired` when one's time is up, before or after the sweep, until the order is priced and reserved again. One reserved before its discount ended commits within its time. Returns the committed redemptions; none reserved, or all released, is `Ok(vec![])`. |
| `order.release_discounts()` | Releases the `Reserved` and `Committed` redemptions and gives their uses back. Returns them; none is `Ok(vec![])`. |
| `Discount::sweep()` | Expires the reservations past their time and gives their uses back. Returns how many. |
| `redemption.source::<Order>()` | `Option<Order>`: the model it belongs to. |

One order's reserves, commits and releases run one at a time, on any server, and the last sets what
it has: when two checkouts of one order race, an earlier reserve's `Vec<Redemption>` may be
replaced, so read `order.redemptions()`, or commit, before charging. A release gives the customer's
use back, so a refunded customer can use a once-per-customer code again.

## Models

| Model | Key fields |
| --- | --- |
| `Discount` | `id`, `organization_id`, `title`, `method`, `kind`, `class`, `amount_off: OptionalMoney`, `percent_off: Percent`, `buy_quantity`, `get_quantity`, `min_subtotal: OptionalMoney`, `min_quantity`, `starts_at`, `ends_at`, `max_uses`, `uses`, `max_uses_per_customer`, `disabled`, `combines_with_product`, `combines_with_order`, `combines_with_shipping`, `codes`, `items`, `redemptions` |
| `DiscountCode` | `id`, `discount_id`, `organization_id`, `code` (upper case), `max_uses` (1 for bulk), `uses` |
| `DiscountItem` | `id`, `discount_id`, `role: ItemRole`, `item: Item` (`match_by`, `value`) |
| `Redemption` | `id`, `discount_id`, `code_id`, `code`, `customer`, `source_type`, `source_id`, `status`, `amount`, `expires_at`, `active_key` |

| Enum | Values |
| --- | --- |
| `DiscountMethod` | `Code`, `Automatic` |
| `DiscountKind` | `AmountOff`, `PercentOff`, `FreeShipping`, `BuyXGetY` |
| `DiscountClass` | `Product`, `Order`, `Shipping` |
| `RedemptionStatus` | `Reserved`, `Committed`, `Released`, `Expired` |
| `ReleaseReason` | `Released`, `Expired` |
| `ItemMatch` | `Id`, `Tag` |
| `ItemRole` | `Discounted`, `Bought` |

`OptionalMoney::money()` is the `Option<Money>` it holds. `Percent::of(10)`, `"12.5".parse()` and
`percent.is_some()` make and check a percent. `discount.uses` counts the `Reserved` and `Committed`
redemptions. **Mass updates skip the counts**: `Discount::query().update(..)` and `db::table(..)`
on `uses` or `discount_redemptions` change them without the conditional updates and without an
event. The CHECKs still keep each count from going below zero.

## Events

Each is `#[non_exhaustive]` with an `id` (a ULID). They implement `DiscountEvent`.

| Event | Fields | When |
| --- | --- | --- |
| `DiscountRedeemed` | `redemption_id`, `discount_id`, `code`, `customer`, `source_type`, `source_id`, `amount` | A reservation is committed. |
| `DiscountReleased` | the same, `reason: ReleaseReason`, `redeemed` (committed first) | A redemption is released, or a reservation expires. |

Events are written to `discount_outbox` in the transaction that made the change and published by
a one-second tick: **at least once**. `Outbox::publish()` publishes now, and `Outbox::pending()`
counts what's waiting. `Inbox::once(consumer, event_id, work)` runs `work` once per consumer and
event, and is how a listener marked `#[listener(queued)]` survives a second delivery.

## Commands

| Command | Does |
| --- | --- |
| `discount:sweep` | Expires reservations past their time (`Discount::sweep`). Prints `Expired N reservations.` on stderr: check it with `assert_error_output_contains`. Scheduled every minute. |

## Organizations

With the `organization` feature, `organization_id` is the current organization's id when a
discount is made (0 outside one, and without the feature). A code is unique per organization.
Pricing looks only at the basket's organization: the current one, or `basket.in_organization(&org)`.
`Discount::find_by_code` looks in the current one. Reserving another organization's discount while
one is current is `NotInOrganization`. `Discount::scoped()`, `Scoped<Discount>` and
`Discount::without_organization_scope()` are laravel-organization's.

## Testing your app

`laravel_discount::testing`:

| Function | Does |
| --- | --- |
| `basket([(id, quantity, "19.00")])` | A USD basket of untagged lines: any integer quantity. |
| `basket([(id, quantity, "19.00", ["tag"])])` | The same with tags. One call's lines have one shape: give each its tags, `vec![..]` when their numbers differ and `vec![]` for none. |
| `expire(&order).await` | The order's reservations' time is up now, for the sweep or a commit. |
| `end(&discount).await` | Its `ends_at` is a second ago, by the database's clock, which `app.travel(..)` doesn't move. |
| `start(&discount).await` | Its `starts_at` is a second ago, by the database's clock. |
| `assert_uses(&discount, n).await` | Panics unless the discount has `n` uses. |
| `assert_redeemed(&order, &["CODE"]).await` | Panics unless the codes the order committed are these, in any order and case. |

An event reaches a listener once it's published: under `event::fake()`, call `Outbox::publish()`
before `events.assert_dispatched::<DiscountRedeemed>()`. To feed a listener the event, as
`app.listener(listener, event)` takes it, copy it out of the fake:
`(*events.dispatched::<DiscountRedeemed>()[0]).clone()`. The README's
[Test your app](../README.md#test-your-app) has the whole test.

## Errors

`laravel_discount::Error` is `#[non_exhaustive]`. `Error::from_laravel(&error)` finds it in a
`laravel::Error`, `.message()` is the plain text for a customer and `.code()` the machine name.
The `DiscountError` trait puts an `is_*()` check on `laravel::Error` for each. A JSON request gets
`{"message": .., "error": code, ..fields}`; a 500 is left to the app's handler. A message names
the code as the customer typed it: escape it in HTML.

| Error (`is_*`) | Fields | HTTP | What to do |
| --- | --- | --- | --- |
| `CodeNotFound` (`code_not_found`) | `code` | 422 | Ask the customer to check the code. It's also a code before its `starts_at`, or of a disabled discount. |
| `Expired` (`expired`) | `code` | 422 | Take the code off the basket, or extend `ends_at`. At reserve, it's also an automatic discount disabled since it was priced. |
| `CustomerRequired` (`customer_required`) | `code` | 422 | Ask them to sign in, and give the basket `.customer(..)`. |
| `MinimumSubtotal` (`minimum_subtotal`) | `code`, `minimum` | 422 | Tell them how much more to spend. |
| `MinimumQuantity` (`minimum_quantity`) | `code`, `minimum` | 422 | Tell them how many more items. |
| `NoQualifyingItems` (`no_qualifying_items`) | `code` | 422 | The basket has none of its items. |
| `WrongCurrency` (`wrong_currency`) | `code`, `currency` | 422 | Make a discount for each currency. |
| `NothingOff` (`nothing_off`) | `code` | 422 | Buy X get Y needs a full set; or the lines cost nothing now. |
| `UsedUp` (`used_up`) | `code` | 409 | Take it off the basket, or raise `max_uses`. |
| `AlreadyUsed` (`already_used`) | `code` | 409 | Take it off the basket. |
| `DoesntCombine` (`doesnt_combine`) | `code`, `with` | 409 | Keep the one that saves more, or give each `.combines_with(..)` the other's class. |
| `ReservationExpired` (`reservation_expired`) | `code` | 409 | Price the basket and reserve again, then commit. |
| `CodeTaken` (`code_taken`) | `code` | 409 | Pick another code; for bulk, a longer `.length(..)`. |
| `NotInOrganization` (`not_in_organization`) | `discount_id` (not in the JSON) | 404 | Use the current organization's discount. |
| `Invalid` (`invalid`) | `message` | 422 | Fix the argument or the basket, as `message` says. |
| `Config` (`config`) | `setting`, `message` | 500 | Fix the setting. |
| `Money` (`money`) | laravel-currency's | 422 | An amount the currency can't hold. |

## Tables and settings

| Setting | Env | Default | Does |
| --- | --- | --- | --- |
| `DiscountConfig::reserve_for` | `DISCOUNT_RESERVE_MINUTES` | 15 | How long a reservation lasts when it doesn't say. Under a minute or over 30 days fails at boot (`Config`). |

| Table | Holds | Constraints |
| --- | --- | --- |
| `discounts` | `Discount` | index `(organization_id, method)`; `CHECK (uses >= 0)` |
| `discount_codes` | `DiscountCode` | unique `(organization_id, code)`; `CHECK (uses >= 0)` |
| `discount_items` | `DiscountItem` | unique `(discount_id, role, match_by, value)` |
| `discount_redemptions` | `Redemption` | unique `active_key`; index `(status, expires_at)`, `(source_type, source_id, status)` |
| `discount_customer_uses` | each customer's uses of a discount | primary `(discount_id, customer)`; `CHECK (uses >= 0)` |
| `discount_sources` | each order that has reserved, whose row its reserves, commits and releases take in turn | primary `(source_type, source_id)` |
| `discount_outbox` | unpublished events | unique `event_id`; index `(published_at, id)` |
| `discount_inbox` | events a consumer has handled | primary `(consumer, event_id)` |

Times are the database's clock. Gift cards, store credit, a price per currency for one amount off,
a cap on a percent, an amount off each item, the cheapest-item rule, customer segments and
discounts on shipping rates other than free aren't in this version.

## Testing the crate

```sh
# SQLite, everything
cargo test --all-features --features laravel/database-sqlite

# PostgreSQL 16
TEST_DATABASE_URL=postgres://postgres:password@127.0.0.1:5432/discount \
  cargo test --all-features --features laravel/database-postgres --lib --tests

# MySQL 8.4
TEST_DATABASE_URL=mysql://root:password@127.0.0.1:3306/discount \
  cargo test --all-features --features laravel/database-mysql --lib --tests
```

`laravel-rust-database` builds only with a database feature, so every cargo command needs one.
`tests/distributed.rs` runs three servers on one database. CI runs the SQLite tests, clippy with
`-D warnings` on default, all and no default features, the docs build, and the PostgreSQL and
MySQL jobs above.
