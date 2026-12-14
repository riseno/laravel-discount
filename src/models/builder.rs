use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db;
use laravel::time::Timestamp;
use laravel_currency::Money;

use crate::integrations::organization::current_organization;
use crate::models::code::normalize;
use crate::models::codes::generate;
use crate::{
    Discount, DiscountClass, DiscountCode, DiscountItem, DiscountKind, DiscountMethod, Error, Item,
    ItemRole, Percent,
};

/// Times a create runs again when the database cancels it for a deadlock.
const ATTEMPTS: u32 = 5;

/// The most a quantity or a limit can be.
const MOST: i64 = 1_000_000_000;

/// A discount being made: [`Discount::code`], [`Discount::automatic`] or [`Discount::bulk`]
/// starts one, a setter says what it takes off, and `create()` or awaiting it writes it with its
/// items and codes, in one transaction.
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example() -> laravel::Result<()> {
/// let summer = Discount::code("SUMMER10").percent(10).create().await?;
/// let socks = Discount::automatic("Socks on us")
///     .buy(2, [Item::tag("shirt")])
///     .get(1, [Item::tag("socks")])
///     .await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a discount is written when it's created or awaited"]
pub struct PendingDiscount {
    title: Option<String>,
    code: Option<String>,
    /// A bulk discount's count of codes, with its `prefix` and `length`.
    pub(super) count: Option<u32>,
    pub(super) prefix: Option<String>,
    pub(super) length: Option<usize>,
    amount: Option<Money>,
    percent: Percent,
    free_shipping: bool,
    buy: Option<(i64, Vec<Item>)>,
    get: Option<(i64, Vec<Item>)>,
    on: Vec<Item>,
    min_subtotal: Option<Money>,
    min_quantity: Option<i64>,
    starts_at: Option<Timestamp>,
    ends_at: Option<Timestamp>,
    disabled: bool,
    max_uses: Option<i64>,
    max_uses_per_customer: Option<i64>,
    combines_with_product: bool,
    combines_with_order: bool,
    combines_with_shipping: bool,
}

impl Discount {
    /// A discount a customer applies with `code`. It's trimmed and kept in upper case, and
    /// matched without case; its title is the code, unless `.title(..)` says.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let summer = Discount::code("SUMMER10").percent(10).create().await?;
    /// # Ok(()) }
    /// ```
    pub fn code(code: impl Into<String>) -> PendingDiscount {
        PendingDiscount::new(None, Some(code.into()))
    }

    /// A discount with no code, titled `title`: it applies on its own when its conditions hold.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let sale = Discount::automatic("Summer sale")
    ///     .percent(20)
    ///     .on([Item::tag("summer")])
    ///     .create()
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn automatic(title: impl Into<String>) -> PendingDiscount {
        PendingDiscount::new(Some(title.into()), None)
    }
}

impl PendingDiscount {
    /// A discount titled `title`, with `code`, that takes nothing off yet.
    pub(super) fn new(title: Option<String>, code: Option<String>) -> Self {
        Self {
            title,
            code,
            count: None,
            prefix: None,
            length: None,
            amount: None,
            percent: Percent::default(),
            free_shipping: false,
            buy: None,
            get: None,
            on: Vec::new(),
            min_subtotal: None,
            min_quantity: None,
            starts_at: None,
            ends_at: None,
            disabled: false,
            max_uses: None,
            max_uses_per_customer: None,
            combines_with_product: false,
            combines_with_order: false,
            combines_with_shipping: false,
        }
    }

    /// Takes `amount` off, once per order: an `AmountOff`. It's above zero.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// # fn example() -> Result<(), laravel_currency::Error> {
    /// let pending = Discount::code("TENOFF").amount(Money::of("10.00", "USD")?);
    /// # Ok(()) }
    /// ```
    pub fn amount(mut self, amount: Money) -> Self {
        self.amount = Some(amount);
        self
    }

    /// Takes `percent` off: a `PercentOff`, over 0 and up to 100. With `.buy(..).get(..)`, it's
    /// the percent off the Y instead of free.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let ten = Discount::code("SUMMER10").percent(10);
    /// let half = Discount::code("HALF").percent("12.5");
    /// ```
    pub fn percent(mut self, percent: impl Into<Percent>) -> Self {
        self.percent = percent.into();
        self
    }

    /// Takes the shipping off: a `FreeShipping`.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("SHIPFREE").free_shipping();
    /// ```
    pub fn free_shipping(mut self) -> Self {
        self.free_shipping = true;
        self
    }

    /// The X of a buy X get Y: `quantity` of `items` must be bought. `.get(..)` says the Y.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::automatic("Socks on us")
    ///     .buy(2, [Item::tag("shirt")])
    ///     .get(1, [Item::tag("socks")]);
    /// ```
    pub fn buy(mut self, quantity: i64, items: impl IntoIterator<Item = Item>) -> Self {
        self.buy = Some((quantity, unique(items)));
        self
    }

    /// The Y of a buy X get Y: `quantity` of `items` are free, or `.percent(..)` off, for each X
    /// bought.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::automatic("Second shirt half off")
    ///     .buy(1, [Item::tag("shirt")])
    ///     .get(1, [Item::tag("shirt")])
    ///     .percent(50);
    /// ```
    pub fn get(mut self, quantity: i64, items: impl IntoIterator<Item = Item>) -> Self {
        self.get = Some((quantity, unique(items)));
        self
    }

    /// The lines an amount or percent applies to, instead of every line: it's a `Product`
    /// discount, not an `Order` one.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("SUMMER10")
    ///     .percent(10)
    ///     .on([Item::tag("summer"), Item::id("TSHIRT-S-RED")]);
    /// ```
    pub fn on(mut self, items: impl IntoIterator<Item = Item>) -> Self {
        self.on = unique(items);
        self
    }

    /// The least the lines it applies to must cost: zero or more.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// # fn example() -> Result<(), laravel_currency::Error> {
    /// let pending = Discount::code("TENOFF")
    ///     .amount(Money::of("10.00", "USD")?)
    ///     .min_subtotal(Money::of("50.00", "USD")?);
    /// # Ok(()) }
    /// ```
    pub fn min_subtotal(mut self, minimum: Money) -> Self {
        self.min_subtotal = Some(minimum);
        self
    }

    /// The fewest units the lines it applies to must have: 1 to 1,000,000,000.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("THREEFOR10").percent(10).min_quantity(3);
    /// ```
    pub fn min_quantity(mut self, minimum: i64) -> Self {
        self.min_quantity = Some(minimum);
        self
    }

    /// When it starts, by the database's clock; it's from when it's made unless this says.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// # fn example() -> Result<(), laravel::time::Error> {
    /// let pending = Discount::code("SUMMER10")
    ///     .percent(10)
    ///     .starts_at("2027-06-01T00:00:00Z".parse()?);
    /// # Ok(()) }
    /// ```
    pub fn starts_at(mut self, starts_at: Timestamp) -> Self {
        self.starts_at = Some(starts_at);
        self
    }

    /// When it ends, by the database's clock: after `.starts_at(..)`. It never ends unless this
    /// says.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// # fn example() -> Result<(), laravel::time::Error> {
    /// let pending = Discount::code("SUMMER10")
    ///     .percent(10)
    ///     .ends_at("2027-09-01T00:00:00Z".parse()?);
    /// # Ok(()) }
    /// ```
    pub fn ends_at(mut self, ends_at: Timestamp) -> Self {
        self.ends_at = Some(ends_at);
        self
    }

    /// Made switched off, until [`Discount::enable`]: as [`Discount::disable`] leaves it.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("SUMMER10").percent(10).disabled();
    /// ```
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Uses in all, of every code: 1 to 1,000,000,000. There's no limit unless this says.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let first_hundred = Discount::code("EARLY").percent(20).max_uses(100);
    /// ```
    pub fn max_uses(mut self, max_uses: i64) -> Self {
        self.max_uses = Some(max_uses);
        self
    }

    /// Uses per customer: 1 to 1,000,000,000. There's no limit unless this says.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("TWICE").percent(10).max_uses_per_customer(2);
    /// ```
    pub fn max_uses_per_customer(mut self, max_uses: i64) -> Self {
        self.max_uses_per_customer = Some(max_uses);
        self
    }

    /// Once per customer: `.max_uses_per_customer(1)`.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("WELCOME").percent(15).once_per_customer();
    /// ```
    pub fn once_per_customer(self) -> Self {
        self.max_uses_per_customer(1)
    }

    /// What a customer sees: 1 to 255 characters. A code's is the code unless this says.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("SUMMER10").percent(10).title("Summer sale");
    /// ```
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Stacks with discounts of `class` that combine with this one's. Call it once for each
    /// class.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::code("SHIPFREE")
    ///     .free_shipping()
    ///     .combines_with(DiscountClass::Product)
    ///     .combines_with(DiscountClass::Order);
    /// ```
    pub fn combines_with(mut self, class: DiscountClass) -> Self {
        match class {
            DiscountClass::Product => self.combines_with_product = true,
            DiscountClass::Order => self.combines_with_order = true,
            DiscountClass::Shipping => self.combines_with_shipping = true,
        }
        self
    }

    /// Writes the discount, its items and its code or codes, in one transaction, and returns
    /// it. Awaiting the pending discount does the same.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let ten_off = Discount::code("TENOFF")
    ///     .amount(Money::of("10.00", "USD")?)
    ///     .min_subtotal(Money::of("50.00", "USD")?)
    ///     .once_per_customer()
    ///     .create()
    ///     .await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for an argument it can't take, and [`Error::CodeTaken`] when another
    /// discount in the organization has the code, in any case: either way nothing is written.
    /// The database's, when it can't be written.
    pub async fn create(self) -> laravel::Result<Discount> {
        self.check()?;
        self.check_bulk()?;
        let code = self.code.as_deref().map(normalize);
        if let Some(code) = &code
            && DiscountCode::find_in(current_organization(), code)
                .await?
                .is_some()
        {
            return Err(Error::CodeTaken { code: code.clone() }.into());
        }
        let (kind, class) = self.kind_and_class();
        let title = self
            .title
            .clone()
            .or_else(|| code.clone())
            .unwrap_or_default();
        let method = if code.is_some() || self.count.is_some() {
            DiscountMethod::Code
        } else {
            DiscountMethod::Automatic
        };

        db::transaction_with_attempts(ATTEMPTS, async |_| {
            let discount = Discount::create()
                .title(title.clone())
                .method(method)
                .kind(kind)
                .class(class)
                .amount_off(self.amount)
                .percent_off(self.percent.clone())
                .buy_quantity(self.buy.as_ref().map(|(quantity, _)| *quantity))
                .get_quantity(self.get.as_ref().map(|(quantity, _)| *quantity))
                .min_subtotal(self.min_subtotal)
                .min_quantity(self.min_quantity)
                .starts_at(self.starts_at)
                .ends_at(self.ends_at)
                .disabled(self.disabled)
                .max_uses(self.max_uses)
                .max_uses_per_customer(self.max_uses_per_customer)
                .combines_with_product(self.combines_with_product)
                .combines_with_order(self.combines_with_order)
                .combines_with_shipping(self.combines_with_shipping)
                .await?;

            let bought = self.buy.iter().flat_map(|(_, items)| items);
            let discounted = self.get.iter().flat_map(|(_, items)| items).chain(&self.on);
            let items = bought
                .map(|item| (ItemRole::Bought, item))
                .chain(discounted.map(|item| (ItemRole::Discounted, item)));
            for (role, item) in items {
                DiscountItem::create()
                    .discount_id(discount.id)
                    .role(role)
                    .item(item.clone())
                    .await?;
            }

            if let Some(code) = &code {
                DiscountCode::create()
                    .discount_id(discount.id)
                    .code(code.clone())
                    .await
                    .map_err(|error| {
                        if db::is_unique_violation(&error) {
                            Error::CodeTaken { code: code.clone() }.into()
                        } else {
                            error
                        }
                    })?;
            }
            self.insert_bulk_codes(&discount, generate).await?;
            Ok(discount)
        })
        .await
    }

    /// The discount's kind, from the setter that says what it takes off, and its class, from
    /// the kind. [`check`](Self::check) has made sure one says.
    fn kind_and_class(&self) -> (DiscountKind, DiscountClass) {
        if self.free_shipping {
            (DiscountKind::FreeShipping, DiscountClass::Shipping)
        } else if self.buy.is_some() {
            (DiscountKind::BuyXGetY, DiscountClass::Product)
        } else {
            let kind = if self.amount.is_some() {
                DiscountKind::AmountOff
            } else {
                DiscountKind::PercentOff
            };
            let class = if self.on.is_empty() {
                DiscountClass::Order
            } else {
                DiscountClass::Product
            };
            (kind, class)
        }
    }

    /// The call that started it, for a message: `Discount::code("SUMMER10")`.
    pub(super) fn call(&self) -> String {
        let title = self.title.as_deref().unwrap_or_default();
        match (&self.code, self.count) {
            (Some(code), _) => format!("Discount::code({code:?})"),
            (None, Some(count)) => format!("Discount::bulk({title:?}, {count})"),
            (None, None) => format!("Discount::automatic({title:?})"),
        }
    }

    /// [`Error::Invalid`] for an argument the discount can't have, before anything is written.
    fn check(&self) -> Result<(), Error> {
        let call = self.call();
        if let Some(code) = &self.code {
            let code = normalize(code);
            if !(1..=64).contains(&code.len()) || !is_code(&code) {
                return Err(Error::invalid(
                    "A code must be 1 to 64 letters, digits, dashes or underscores.",
                    format!(
                        "{call} isn't 1 to 64 of A-Z, 0-9, - and _ once trimmed: give a code such as \"SUMMER10\""
                    ),
                ));
            }
        }
        if let Some(title) = &self.title
            && (title.trim().is_empty() || title.chars().count() > 255)
        {
            return Err(Error::invalid(
                "A title must be 1 to 255 characters.",
                format!(
                    "{call}'s title isn't 1 to 255 characters: give one such as .title(\"Summer sale\")"
                ),
            ));
        }

        if self.buy.is_some() != self.get.is_some() {
            let (has, lacks) = if self.buy.is_some() {
                ("buy", "get")
            } else {
                ("get", "buy")
            };
            return Err(Error::invalid(
                "Buy X get Y needs the items bought and the items discounted.",
                format!(
                    "{call} has .{has}(..) and no .{lacks}(..): give .{lacks}(quantity, items) too"
                ),
            ));
        }
        let given: Vec<&str> = [
            (self.amount.is_some(), ".amount(..)"),
            (self.percent.is_some() && self.buy.is_none(), ".percent(..)"),
            (self.free_shipping, ".free_shipping()"),
            (self.buy.is_some(), ".buy(..).get(..)"),
        ]
        .into_iter()
        .filter_map(|(set, setter)| set.then_some(setter))
        .collect();
        match given.as_slice() {
            [_] => {}
            [] => {
                return Err(Error::invalid(
                    "A discount must take something off.",
                    format!(
                        "{call} takes nothing off: give it one of .amount(..), .percent(..), .free_shipping() or .buy(..).get(..)"
                    ),
                ));
            }
            several => {
                return Err(Error::invalid(
                    "A discount takes off one thing: an amount, a percent, free shipping, or buy X get Y.",
                    format!(
                        "{call} has {}: give it one, and make a discount for each of the others",
                        several.join(" and ")
                    ),
                ));
            }
        }
        if self.buy.is_some() && !self.on.is_empty() {
            return Err(Error::invalid(
                "Buy X get Y discounts the items it gets.",
                format!(
                    "{call} has .on(..) and .buy(..).get(..): give the items it discounts to .get(..)"
                ),
            ));
        }

        if self.percent.is_some() && !self.percent.is_valid() {
            return Err(Error::invalid(
                "A percent must be over 0 and up to 100.",
                format!(
                    ".percent({}) isn't over 0 and up to 100: give a percent such as 10 or \"12.5\"",
                    self.percent
                ),
            ));
        }
        if let Some(amount) = self.amount
            && amount.amount <= 0
        {
            return Err(Error::invalid(
                "An amount off must be more than zero.",
                format!(
                    ".amount({amount}) isn't above zero: give the amount to take off, such as Money::of(\"10.00\", \"USD\")"
                ),
            ));
        }
        if let Some(minimum) = self.min_subtotal
            && minimum.amount < 0
        {
            return Err(Error::invalid(
                "A minimum subtotal can't be below zero.",
                format!(
                    ".min_subtotal({minimum}) is below zero: give zero or more, or leave it out"
                ),
            ));
        }

        let limits = [
            ("min_quantity", self.min_quantity),
            ("max_uses", self.max_uses),
            ("max_uses_per_customer", self.max_uses_per_customer),
        ];
        for (setter, limit) in limits {
            if let Some(limit) = limit
                && !(1..=MOST).contains(&limit)
            {
                return Err(Error::invalid(
                    "Quantities and limits must be 1 to 1,000,000,000.",
                    format!(".{setter}({limit}) is out of range: give 1 to 1,000,000,000"),
                ));
            }
        }
        for (setter, half) in [("buy", &self.buy), ("get", &self.get)] {
            let Some((quantity, items)) = half else {
                continue;
            };
            if !(1..=MOST).contains(quantity) {
                return Err(Error::invalid(
                    "Quantities and limits must be 1 to 1,000,000,000.",
                    format!(".{setter}({quantity}, ..) is out of range: give 1 to 1,000,000,000"),
                ));
            }
            if items.is_empty() {
                return Err(Error::invalid(
                    "Buy X get Y needs the items bought and the items discounted.",
                    format!(
                        ".{setter}({quantity}, ..) has no items: give one or more, such as [Item::tag(\"shirt\")]"
                    ),
                ));
            }
        }

        if let (Some(starts_at), Some(ends_at)) = (self.starts_at, self.ends_at)
            && starts_at >= ends_at
        {
            return Err(Error::invalid(
                "A discount must start before it ends.",
                format!(
                    ".starts_at({starts_at}) isn't before .ends_at({ends_at}): give a start before the end"
                ),
            ));
        }
        Ok(())
    }
}

/// Whether `code` is only `A-Z`, `0-9`, `-` and `_`.
pub(super) fn is_code(code: &str) -> bool {
    code.bytes().all(|byte| {
        byte.is_ascii_uppercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
    })
}

/// `items` without repeats, as a discount has each item once in each role.
fn unique(items: impl IntoIterator<Item = Item>) -> Vec<Item> {
    let mut unique = Vec::new();
    for item in items {
        if !unique.contains(&item) {
            unique.push(item);
        }
    }
    unique
}

impl IntoFuture for PendingDiscount {
    type Output = laravel::Result<Discount>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.create())
    }
}
