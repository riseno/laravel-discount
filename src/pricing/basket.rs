use std::fmt::Display;

use laravel_currency::{Currency, Money};

use crate::Error;
use crate::integrations::organization::current_organization;

/// The most units a line can have.
const MOST_UNITS: i64 = 1_000_000_000;

/// [`Error::Invalid`] for a customer too long to count: `customer_uses` is a column of 255, and a
/// longer one would be cut on MySQL, so its row would never be the customer's.
pub(crate) fn check_customer(customer: Option<&str>) -> Result<(), Error> {
    match customer.map(|customer| customer.chars().count()) {
        Some(length) if length > 255 => Err(Error::invalid(
            "We couldn't check this discount for your account.",
            format!(
                "The basket's customer is {length} characters long: give an id of 255 or fewer, such as user.id"
            ),
        )),
        _ => Ok(()),
    }
}

/// What the app prices: lines in one currency, the customer for per-customer limits, and the
/// codes the customer entered. laravel-cart turns a cart into one with
/// `impl From<&Cart> for Basket`; an app that isn't a shop builds one, as here.
///
/// ```
/// use laravel_discount::prelude::*;
///
/// let basket = Basket::new(Currency::of("USD")?)
///     .line(Line::new("TSHIRT-S-RED", 2, Money::of("19.00", "USD")?).tags(["shirt", "summer"]))
///     .customer(42)
///     .code("summer10");
/// assert_eq!(basket.customer.as_deref(), Some("42"));
/// # Ok::<_, laravel_currency::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Basket {
    /// The currency of every line, and of the pricing.
    pub currency: Currency,
    /// The lines, in the order the pricing gives them back.
    pub lines: Vec<Line>,
    /// Who is buying, such as a user's id: per-customer limits count by it.
    pub customer: Option<String>,
    /// The codes entered, as typed: matched without case.
    pub codes: Vec<String>,
    /// The organization whose discounts apply: `None` is the current one.
    pub(crate) organization_id: Option<i64>,
}

impl Basket {
    /// An empty basket in `currency`.
    ///
    /// ```
    /// use laravel_discount::prelude::*;
    ///
    /// let basket = Basket::new(Currency::of("EUR")?);
    /// # Ok::<_, laravel_currency::Error>(())
    /// ```
    #[must_use]
    pub const fn new(currency: Currency) -> Self {
        Self {
            currency,
            lines: Vec::new(),
            customer: None,
            codes: Vec::new(),
            organization_id: None,
        }
    }

    /// The basket with `line` added at the end.
    ///
    /// ```
    /// use laravel_discount::prelude::*;
    ///
    /// let basket = Basket::new(Currency::of("USD")?)
    ///     .line(Line::new("MUG", 1, Money::of("12.00", "USD")?));
    /// # Ok::<_, laravel_currency::Error>(())
    /// ```
    #[must_use]
    pub fn line(mut self, line: Line) -> Self {
        self.lines.push(line);
        self
    }

    /// The basket for `customer`, such as `user.id`: per-customer limits count by it, and need
    /// it. Give an id that stays the customer's and isn't anyone else's, of 255 characters or
    /// fewer, rather than an email they could change.
    ///
    /// ```
    /// use laravel_discount::prelude::*;
    ///
    /// let basket = Basket::new(Currency::of("USD")?).customer(42);
    /// # Ok::<_, laravel_currency::Error>(())
    /// ```
    #[must_use]
    pub fn customer(mut self, customer: impl Display) -> Self {
        self.customer = Some(customer.to_string());
        self
    }

    /// The basket with `code` entered: repeat it for each code the cart holds.
    ///
    /// ```
    /// use laravel_discount::prelude::*;
    ///
    /// let basket = Basket::new(Currency::of("USD")?).code("SUMMER10").code("SHIPFREE");
    /// # Ok::<_, laravel_currency::Error>(())
    /// ```
    #[must_use]
    pub fn code(mut self, code: impl Into<String>) -> Self {
        self.codes.push(code.into());
        self
    }

    /// The basket priced with `organization`'s discounts rather than the current one's, as for a
    /// guest in a shop's storefront.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # fn example(shop: &laravel_organization::Organization) -> Result<(), laravel_currency::Error> {
    /// let basket = Basket::new(Currency::of("USD")?).in_organization(shop);
    /// # Ok(()) }
    /// ```
    #[cfg(feature = "organization")]
    #[must_use]
    pub const fn in_organization(
        mut self,
        organization: &laravel_organization::Organization,
    ) -> Self {
        self.organization_id = Some(organization.id);
        self
    }

    /// The organization whose discounts apply.
    pub(crate) fn organization_id(&self) -> i64 {
        self.organization_id.unwrap_or_else(current_organization)
    }

    /// [`Error::Invalid`] for a line the basket can't price, or a customer too long to count.
    pub(crate) fn check(&self) -> Result<(), Error> {
        check_customer(self.customer.as_deref())?;
        for line in &self.lines {
            if !(1..=MOST_UNITS).contains(&line.quantity) {
                return Err(Error::invalid(
                    "An item's quantity must be 1 or more.",
                    format!(
                        "Line {:?} has a quantity of {}: give 1 to 1,000,000,000, and leave out a line with none",
                        line.id, line.quantity
                    ),
                ));
            }
            if line.unit.currency != self.currency {
                return Err(Error::invalid(
                    "Every item must be priced in the cart's currency.",
                    format!(
                        "Line {:?} is in {} and the basket in {}: give Basket::new(..) the lines' currency",
                        line.id, line.unit.currency, self.currency
                    ),
                ));
            }
            if line.unit.amount < 0 {
                return Err(Error::invalid(
                    "An item's price can't be below zero.",
                    format!(
                        "Line {:?} has a unit of {}: give its price, and take money off with a discount",
                        line.id, line.unit
                    ),
                ));
            }
        }
        Ok(())
    }
}

impl From<&Self> for Basket {
    fn from(basket: &Self) -> Self {
        basket.clone()
    }
}

/// A line of a [`Basket`]: the app's id for it, such as a SKU, how many, the price of one, and
/// the tags a discount's [`Item::tag`](crate::Item::tag) matches.
///
/// ```
/// use laravel_discount::prelude::*;
///
/// let line = Line::new("TSHIRT-S-RED", 2, Money::of("19.00", "USD")?).tags(["shirt", "summer"]);
/// assert_eq!(line.tags, ["shirt", "summer"]);
/// # Ok::<_, laravel_currency::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Line {
    /// The app's id, which [`Item::id`](crate::Item::id) matches.
    pub id: String,
    /// How many: 1 to 1,000,000,000.
    pub quantity: i64,
    /// The price of one, in the basket's currency.
    pub unit: Money,
    /// The app's tags, such as a collection's handle, which [`Item::tag`](crate::Item::tag)
    /// matches.
    pub tags: Vec<String>,
}

impl Line {
    /// `quantity` of `id` at `unit` each, with no tags. The quantity is any integer type, such as
    /// a cart's `u32`, `u64` or `usize`: one outside 1 to 1,000,000,000 is `Invalid` when the
    /// basket is priced.
    ///
    /// ```
    /// use laravel_discount::prelude::*;
    ///
    /// let quantity: u32 = 3;
    /// let line = Line::new("MUG", quantity, Money::of("12.00", "USD")?);
    /// # Ok::<_, laravel_currency::Error>(())
    /// ```
    #[must_use]
    pub fn new(id: impl Into<String>, quantity: impl TryInto<i64>, unit: Money) -> Self {
        Self {
            id: id.into(),
            // Too large for an i64 is too many, which check refuses
            quantity: quantity.try_into().unwrap_or(i64::MAX),
            unit,
            tags: Vec::new(),
        }
    }

    /// The line with `tags` added.
    ///
    /// ```
    /// use laravel_discount::prelude::*;
    ///
    /// let line = Line::new("MUG", 1, Money::of("12.00", "USD")?).tags(["kitchen"]);
    /// # Ok::<_, laravel_currency::Error>(())
    /// ```
    #[must_use]
    pub fn tags(mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tags.extend(tags.into_iter().map(Into::into));
        self
    }
}
