# API sketch

**This is the design from before the code, not the API as shipped.** The README and `docs/api.md`
describe what shipped, and they win wherever they differ. The sketch shows the public API on one
screen, the concepts it has and the ones it leaves out, and why. After it, a security review and a
dogfood shop changed these:

- an order's reserves, commits and releases run one at a time, through the `discount_sources` table;
- `discount.disable()`, `discount.enable()` and `.disabled()` switch a discount off, and its codes
  are `CodeNotFound`, as is a code before its `starts_at`;
- `pricing.displaced()` names the codes `Discount::apply` pushed out;
- bulk codes are 8 to 32 characters, and a customer is 255 characters at most;
- `NotInOrganization` leaves the discount's id out of its JSON;
- `Line::new` takes a quantity of any integer type.

## The whole package in one screen

```rust,ignore
use laravel_discount::prelude::*;

// Setup: src/app.rs and the model a redemption belongs to
providers.add(DiscountServiceProvider::new());
impl RedeemsDiscounts for Order {}                                // as Cashier's Billable

// Discounts: a code, or automatic, and what it takes off
Discount::code("SUMMER10").percent(10).create().await?;           // 10% off everything
Discount::code("TENOFF").amount(Money::of("10.00", "USD")?).min_subtotal(Money::of("50.00", "USD")?)
    .once_per_customer().create().await?;
Discount::code("SHIPFREE").free_shipping().combines_with(DiscountClass::Product).create().await?;
Discount::automatic("Summer sale").percent(20).on([Item::tag("summer")])
    .ends_at(end_of_august).combines_with(DiscountClass::Shipping).create().await?;
Discount::automatic("Socks on us").buy(2, [Item::tag("shirt")]).get(1, [Item::tag("socks")]).create().await?;
Discount::bulk("Influencers", 500).prefix("INF-").percent(15).create().await?;   // 500 single-use codes

// Pricing: the app hands over a basket, and gets back every cent, per line and per discount
let basket = Basket::new(Currency::of("USD")?)
    .line(Line::new("TSHIRT-S-RED", 2, Money::of("19.00", "USD")?).tags(["shirt", "summer"]))
    .customer(user.id);                                           // for per-customer limits
let pricing = Discount::price(&basket).await?;                    // the automatic discounts that hold
let pricing = Discount::apply("summer10", &basket).await?;        // and a code: Err(Expired) and the like
pricing.total;                                                    // Money: subtotal - discount, exactly
pricing.lines[0].discounts;                                       // [LineDiscount { discount_id, amount }]
pricing.free_shipping;                                            // true: the cart charges no shipping

// Redemption: reserve at checkout, then commit when paid, or release
order.reserve_discounts(&pricing).await?;                         // 15 minutes; Err(UsedUp) when none are left
order.commit_discounts().await?;                                  // paid: Err(ReservationExpired) when too late
order.release_discounts().await?;                                 // cancelled or refunded: the uses come back

// Schedule (registered by the provider): discount:sweep every minute, the outbox every second

// Tests
let basket = laravel_discount::testing::basket([("SHIRT", 2, "19.00")]);   // USD lines
laravel_discount::testing::assert_uses(&discount, 1).await;
```

## Concepts, and only these

| Concept | What it is |
| --- | --- |
| `Discount` | A model: what is taken off, when, for whom, how often, and what it stacks with |
| `DiscountMethod` | `Code` (the customer enters one) or `Automatic` (it applies when its conditions hold) |
| `DiscountKind` | `AmountOff`, `PercentOff`, `FreeShipping`, `BuyXGetY` |
| `DiscountClass` | What it discounts: `Product` (some lines), `Order` (every line) or `Shipping`; combining is by class |
| `DiscountCode` | A model: one code of a discount, case-insensitive and unique in the organization |
| `Item` | Which lines a discount applies to or needs bought: `Item::id(..)` or `Item::tag(..)`, the app's strings |
| `Basket`, `Line` | What the app prices: lines with an id, a quantity, a unit price and tags, a customer and codes |
| `Pricing` | What pricing gives back: each line's discounts and total, each discount applied, each code refused |
| `RedeemsDiscounts` | A trait for the model a redemption belongs to, such as an order; its key is the idempotency key |
| `Redemption` | A model: one discount used by one order, `Reserved`, then `Committed`, `Released` or `Expired` |
| `DiscountConfig` | The settings, from `DISCOUNT_*` variables |
| Events | `DiscountRedeemed`, `DiscountReleased`, through an outbox |

Left out of pass 1: gift cards, store credit, a price per currency for one amount off, a cap on a
percent, "amount off each item", the cheapest-item rule, customer segments, and discounts on
shipping rates other than free. An amount off is one `Money`, so a discount in another currency
is a discount of its own; `discount_items` and `DiscountClass` leave room for collections and
segments without changing a column.

## Names, and why

- **`Discount::code("SUMMER10")`, `Discount::automatic(title)`**: the owner's line, and Shopify's
  two methods. The builder ends in `.create()`, and is awaitable too. A code's title is the code
  until `.title(..)` says otherwise.
- **`Discount::bulk(title, n)`**, not `Discount::codes(..)`: `#[model]` makes `discount.codes()`
  for the `codes` relation, and an associated function can't share its name. Bulk codes are
  single use, 8 characters from `23456789ABCDEFGHJKMNPQRSTUVWXYZ` (no `0`/`O`, `1`/`I`/`L`) after
  the prefix, unique in the organization, up to 10,000 a call.
- **One builder, checked at `.create()`**: `.amount`, `.percent`, `.free_shipping` and
  `.buy(..).get(..)` choose the kind. Giving two, or none, is `Err(Invalid)` naming them, as is
  `.prefix(..)` on a discount that isn't bulk.
- **`.get(1, items)` is free** unless `.percent(p)` says how much: "buy 2 get 1 free" needs no
  third word, and `.percent(50)` makes it half price. One way to say each.
- **`DiscountClass` and `.combines_with(..)`**, as Shopify has them: two discounts stack when each
  names the other's class. The builder sets the class from the kind: an amount or percent with
  `.on(..)` or a buy X get Y is `Product`, one without is `Order`, and free shipping is
  `Shipping`. The default combines with nothing.
- **`Discount::price(&basket)` and `Discount::apply(code, &basket)`**: the owner's line. Codes
  ride on the basket (`.code(..)`), so a cart prices with every code it holds in one call;
  `apply` adds one more and answers for it. `price` never fails over a code: a refused one is in
  `pricing.rejected`, with the reason a customer can read.
- **`impl Into<Basket>`**: laravel-cart writes `impl From<&Cart> for Basket` and calls
  `Discount::price(&cart)`. An app that isn't a shop builds a `Basket`; nothing here knows what
  a product is.
- **`order.reserve_discounts(&pricing)`**, `commit_discounts()`, `release_discounts()`: the
  calls start from the model, as laravel-inventory's `cart.hold(..)` do after its dogfood, and
  end in `_discounts` so an order that also `HoldsStock` keeps `order.commit()` for stock.
- **`expires_in(30.minutes())`**: `laravel::time::ToSpan`, which the prelude brings in, as in
  laravel-inventory.

## Every public item

`✓` is in the foundation already; the rest is each later step's to build, with this signature.

### Setup

```rust,ignore
DiscountServiceProvider::new() -> Self             // ✓ migrations, the outbox tick, discount:sweep every minute
impl RedeemsDiscounts for Order {}                 // ✓ Key: u64 or i64 (SourceKey, sealed)
order.redemptions() -> db::Builder<Redemption>     // ✓ its Reserved and Committed ones
```

### Settings (`DiscountConfig`, ✓)

| Variable | Default | What it sets |
| --- | --- | --- |
| `DISCOUNT_RESERVE_MINUTES` | `15` | How long a reservation lasts when it doesn't say: 1 minute to 30 days |

### Discounts (step 2)

```rust,ignore
Discount::code(code) -> PendingDiscount            // trimmed; matched without case
Discount::automatic(title) -> PendingDiscount
Discount::bulk(title, count: u32) -> PendingDiscount   // count single-use codes: 1 to 10,000
PendingDiscount
    // what it takes off: exactly one
    .amount(Money)                     // once per order, split across the lines it applies to
    .percent(impl Into<Percent>)       // 10, "12.5" or a Decimal: over 0, up to 100
    .free_shipping()
    .buy(quantity: i64, items).get(quantity: i64, items)   // free, or .percent(p) off the Y
    // conditions
    .on(items: impl IntoIterator<Item = Item>)   // only these lines; default every line
    .min_subtotal(Money)  .min_quantity(i64)     // over the lines it applies to (buy X: the X)
    .starts_at(Timestamp)  .ends_at(Timestamp)   // default: from now, and never ending
    // limits
    .max_uses(i64)                     // in all; reserved and committed uses count
    .max_uses_per_customer(i64)  .once_per_customer()
    // the rest
    .title(text)  .combines_with(DiscountClass)   // repeatable
    .prefix(text)  .length(n)          // bulk only: default none, and 10 (8 to 32)
    .create() -> Discount              // or await it; Err(CodeTaken), Err(Invalid)

Discount::find_by_code(code) -> Option<Discount>   // ✓ in the current organization, without case

Discount fields: id, organization_id, title, method, kind, class, amount_off: OptionalMoney,
    percent_off: Percent, buy_quantity, get_quantity, min_subtotal: OptionalMoney, min_quantity,
    starts_at, ends_at, max_uses, uses, max_uses_per_customer, combines_with_product,
    combines_with_order, combines_with_shipping, created_at, updated_at                 // ✓
discount.codes: HasMany<DiscountCode>  .items: HasMany<DiscountItem>  .redemptions: HasMany<Redemption>   // ✓
discount.combines_with(DiscountClass) -> bool                                          // ✓
DiscountCode fields: id, discount_id, organization_id, code, max_uses, uses, created_at, updated_at   // ✓ code uppercased
DiscountItem fields: id, discount_id, role: ItemRole, item: Item                       // ✓ Discounted or Bought
Item fields: match_by: ItemMatch (Id or Tag), value                                    // ✓ columns match_by, value
Item::id(id)  Item::tag(tag)  item.matches(&Line) -> bool                              // ✓ exact, with case
OptionalMoney  .money() -> Option<Money>                                               // ✓
Percent  .is_some()  Percent::of(Decimal)                                               // ✓
```

- `discount.uses` counts the redemptions that are `Reserved` or `Committed`: a checkout holds its
  use from the moment it reserves, so two can't both take the last one.
- An amount off in USD doesn't apply to a basket in EUR: `WrongCurrency`. A percent applies in
  any currency, and so does a `min_subtotal`-free discount; a minimum is in one currency.
- `update()` (generated) changes a title, a window or a limit. Lowering `max_uses` below `uses`
  refuses no one who has reserved already.

### Pricing (✓ the types, step 3 the rules)

```rust,ignore
Basket::new(Currency) -> Basket                        // ✓
basket.line(Line) .customer(impl Display) .code(code)  // ✓ .code is repeatable
basket.in_organization(&Organization)                  // ✓ feature: a guest's shop; default the current
Line::new(id, quantity: i64, unit: Money) -> Line      // ✓ quantity 1 to 1,000,000,000
line.tags(impl IntoIterator<Item = impl Into<String>>) // ✓

Discount::price(impl Into<Basket>) -> Pricing          // never Err for a code: see .rejected
Discount::apply(code, impl Into<Basket>) -> Pricing    // Err(why this code doesn't apply)

#[non_exhaustive] pub struct Pricing {                  // ✓ Serialize only: reserve the server's, never a client's
    pub subtotal: Money, pub discount: Money, pub total: Money,   // total = subtotal - discount
    pub free_shipping: bool,
    pub lines: Vec<PricedLine>,                         // in the basket's order
    pub applied: Vec<Applied>,                          // in the order they were applied
    pub rejected: Vec<Rejected>,                        // the codes that didn't apply, and why
    pub customer: Option<String>,
}
PricedLine { id, quantity, unit, subtotal, discount, total, discounts: Vec<LineDiscount> }   // ✓
LineDiscount { discount_id, amount }                                                         // ✓
Applied { discount_id, code: Option<String>, code_id: Option<i64>, title, kind, class, amount }   // ✓
Rejected { code, error: Error }                         // ✓ JSON: {"code", "error", "message"}
```

- **A basket it can't price** is `Err(Invalid)` from `price` and `apply` (✓, `Pricing::of`): a
  quantity outside 1 to 1,000,000,000, a line in another currency than the basket's, or a unit
  below zero.
- **Exact**: every amount is whole minor units. A discount's amount is split across its lines in
  proportion to what each still costs, largest remainder first (laravel-currency's
  `Money::allocate`), so the lines add up to the discount, the discounts to `pricing.discount`,
  and no line goes below zero: a discount is capped at what its lines still cost (✓).
- **Percent rounding**: a percent is taken once per discount, of the total of the lines it
  applies to, and rounded down to the minor unit, so a customer never gets more than the percent
  says; then that amount is split as above.
- **Conditions** are measured before any discount: `min_subtotal` and `min_quantity` over the
  lines the discount applies to (for buy X get Y, the bought ones), and the window and the
  limits against the database clock. A limit reached is `UsedUp`, and a customer's
  `AlreadyUsed`; a per-customer limit with no `.customer(..)` is `CustomerRequired`.
- **Buy X get Y**: each time the basket has `buy` units of the bought items and `get` of the
  others, the cheapest `get` units are discounted, and a unit counts once, so "buy 1 get 1" on
  the same items takes the cheaper of each pair. It repeats while the basket has enough.
- **Choosing** (the default the owner set: the best single code, plus the automatic discounts
  that combine with it): every automatic discount that holds and every code that holds is a
  candidate. They're taken largest saving first (a tie goes to the automatic one, then the
  older), and each joins only if it combines with every one taken before it. A code left out is
  `DoesntCombine { with }`, naming the one in its way. Free shipping counts as a saving of 0, so
  give it `.combines_with(..)` to stack it.
- **Order of application**: `Product` discounts, then `Order`, then `Shipping`; within a class,
  in the order they were chosen. A later one takes its percent of what the earlier left.

### Redemption (step 4)

```rust,ignore
order.reserve_discounts(&Pricing) -> PendingReservation    // .expires_in(impl Into<ExactDuration>)
    // awaits to Vec<Redemption>; Err(UsedUp), Err(AlreadyUsed), Err(CodeNotFound), Err(Expired),
    // Err(CustomerRequired), Err(NotInOrganization): nothing was reserved
order.commit_discounts() -> Vec<Redemption>                // Err(ReservationExpired): none committed
order.release_discounts() -> Vec<Redemption>               // Reserved or Committed ones; none is Ok(vec![])
Discount::sweep() -> u64                                   // what discount:sweep runs: reservations expired

Redemption fields: id, discount_id, code_id, code, customer, source_type, source_id, status,
    amount: Money, expires_at, active_key, created_at, updated_at                         // ✓
RedemptionStatus::{Reserved, Committed, Released, Expired}                                // ✓
redemption.source::<M>() -> Option<M>                                                     // ✓
```

- **The order is the idempotency key**: an order has at most one live redemption of each
  discount, which a unique index on `{discount}:{table}:{key}` backs. Reserving again *sets* what
  the order has: the same discount, code and customer keep their use and start the time again,
  one missing from the pricing is released, and a new one is claimed. A retry never counts twice.
- **Limits never overshoot**: in one transaction, a use is claimed with a conditional update,
  `uses = uses + 1 WHERE max_uses IS NULL OR uses < max_uses`, and the window is checked in the
  same `WHERE` against the database clock; then the code's, then the customer's in
  `discount_customer_uses`, the same way. Several discounts are claimed in id order, so two
  checkouts never wait on each other in a circle. Any refusal rolls the whole reservation back.
- **Commit** is conditional on `Reserved` and not past `expires_at` by the database clock: a
  reservation whose time is up refuses, whether or not the sweep has run, and the fix is to
  price and reserve again.
- **Release gives a use back exactly once**: the status changes from `Reserved` or `Committed`
  with a conditional update, and only the request that changed it gives the uses back. The sweep
  does the same for reservations past their time, with `SKIP LOCKED`.
- Reserve trusts the `Pricing` it's given for the amounts and the basket's conditions: reserve
  the pricing the server computed, never one a client sent.

### Events (✓)

```rust,ignore
DiscountRedeemed { id, redemption_id, discount_id, code, customer, source_type, source_id, amount }
DiscountReleased { id, redemption_id, discount_id, code, customer, source_type, source_id, amount,
    reason: ReleaseReason, redeemed: bool }            // Released or Expired; redeemed: after a commit
Outbox::publish() -> u64  Outbox::pending() -> u64     // ✓
Inbox::once(consumer, event_id, work) -> bool          // ✓ a listener's work, once
```

Each is written to the outbox in the transaction that made the change, and published after it,
at least once: a listener that must not run twice wraps its work in `Inbox::once`.
`DiscountRedeemed` is recorded by commit, and `DiscountReleased` by release and the sweep.

### Errors (✓)

`laravel_discount::Error`, each saying what to do next, with a `message()` a customer can read
that names the code (or an automatic discount's title):

| Variant | Status | Customer message |
| --- | --- | --- |
| `CodeNotFound { code }` | 422 | SUMMER10 isn't a valid code. |
| `Expired { code }` | 422 | SUMMER10 has ended. |
| `CustomerRequired { code }` | 422 | Sign in to use SUMMER10. |
| `MinimumSubtotal { code, minimum }` | 422 | Spend $50.00 or more to use SUMMER10. |
| `MinimumQuantity { code, minimum }` | 422 | Add 3 or more items to use SUMMER10. |
| `NoQualifyingItems { code }` | 422 | SUMMER10 doesn't apply to anything in your cart. |
| `WrongCurrency { code, currency }` | 422 | SUMMER10 can only be used when paying in USD. |
| `NothingOff { code }` | 422 | SUMMER10 takes nothing off your cart yet. |
| `UsedUp { code }` | 409 | SUMMER10 has been used up. |
| `AlreadyUsed { code }` | 409 | You've already used SUMMER10. |
| `DoesntCombine { code, with }` | 409 | SUMMER10 can't be combined with Summer sale. |
| `ReservationExpired { code }` | 409 | SUMMER10 was kept for too long: check out again to use it. |
| `CodeTaken { code }` | 409 | Another discount has the code SUMMER10. |
| `NotInOrganization { discount_id }` | 404 | This discount doesn't exist. |
| `Invalid { reason, message }` | 422 | the reason, such as "A percent must be over 0 and up to 100." |
| `Config`, `Money` | 500, 422 | as inventory's |

`error.is_used_up()` and the like test a `laravel::Error`, through the `DiscountError` trait. A
JSON request gets `{"message", "error", ..fields}`, and the developer's message is logged at
`debug`.

### Organizations (✓, feature `organization`)

Discounts and codes have an `organization_id`, 0 without the feature, set from
`Organization::current()` when they're made. A code is unique in an organization, and pricing
looks only at the basket's organization: the current one, or `basket.in_organization(&shop)` for
a guest. `Discount::scoped()`, `Scoped<Discount>` and `without_organization_scope()` are
laravel-organization's, as in laravel-inventory.

### Testing (step 4)

```rust,ignore
laravel_discount::testing::basket(lines: impl IntoIterator<Item = (&str, i64, &str)>) -> Basket   // USD, no tags
laravel_discount::testing::expire(&impl RedeemsDiscounts)     // its reservations' time is up now
laravel_discount::testing::assert_uses(&Discount, i64)
laravel_discount::testing::assert_redeemed(&impl RedeemsDiscounts, codes: &[&str])   // what it committed
```
