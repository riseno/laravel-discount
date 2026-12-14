use laravel::model::{Draft, HasMany, Hooks, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::integrations::organization::current_organization;
use crate::{DiscountCode, DiscountItem, OptionalMoney, Percent, Redemption};

/// How a discount is applied: with a code the customer enters, or on its own when its
/// conditions hold.
///
/// ```
/// use laravel_discount::DiscountMethod;
///
/// assert_eq!(serde_json::to_value(DiscountMethod::Automatic).unwrap(), "automatic");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiscountMethod {
    /// The customer enters one of its codes: `Discount::code(..)` or `Discount::bulk(..)`.
    Code,
    /// It applies with no code: `Discount::automatic(..)`.
    Automatic,
}

/// What a discount takes off.
///
/// ```
/// use laravel_discount::DiscountKind;
///
/// assert_eq!(serde_json::to_value(DiscountKind::BuyXGetY).unwrap(), "buy_x_get_y");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiscountKind {
    /// An amount of money, once per order: `amount_off`.
    AmountOff,
    /// A percent of the lines it applies to: `percent_off`.
    PercentOff,
    /// No shipping charge: the pricing's `free_shipping`, which the cart reads.
    FreeShipping,
    /// `get_quantity` of some lines, free or `percent_off` off, for each `buy_quantity` of
    /// others bought.
    BuyXGetY,
}

/// What a discount discounts, as Shopify's classes: two discounts stack when each combines
/// with the other's class. Within an order, `Product` discounts apply first, then `Order`, then
/// `Shipping`.
///
/// ```
/// use laravel_discount::DiscountClass;
///
/// assert_eq!(serde_json::to_value(DiscountClass::Shipping).unwrap(), "shipping");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiscountClass {
    /// Some lines: an amount or percent `.on(..)` items, or a buy X get Y.
    Product,
    /// Every line: an amount or percent with no `.on(..)`.
    Order,
    /// The shipping: free shipping.
    Shipping,
}

/// A discount: what it takes off, when, for whom, how often, and what it stacks with. Make one
/// with `Discount::code(..)`, `Discount::automatic(..)` or `Discount::bulk(..)`. With the
/// `organization` feature, it belongs to the organization that was current when it was made.
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example() -> laravel::Result<()> {
/// if let Some(discount) = Discount::find_by_code("summer10").await? {
///     println!("{} is used {} times", discount.title, discount.uses);
/// }
/// # Ok(()) }
/// ```
#[model(table = "discounts", hooks)]
#[non_exhaustive]
pub struct Discount {
    pub id: i64,
    /// The organization it belongs to, `0` without the `organization` feature.
    #[default]
    pub organization_id: i64,
    /// What a customer sees, such as "Summer sale": a code's is the code, unless it says.
    pub title: String,
    pub method: DiscountMethod,
    pub kind: DiscountKind,
    pub class: DiscountClass,
    /// An `AmountOff`'s amount, in the columns `amount_off_amount` and `amount_off_currency`.
    #[embed]
    pub amount_off: OptionalMoney,
    /// A `PercentOff`'s percent, or a `BuyXGetY`'s off the Y: none is free.
    #[default]
    pub percent_off: Percent,
    /// A `BuyXGetY`'s X: how many of the `Bought` items.
    pub buy_quantity: Option<i64>,
    /// A `BuyXGetY`'s Y: how many of the `Discounted` items.
    pub get_quantity: Option<i64>,
    /// The least the lines it applies to must cost, in one currency.
    #[embed]
    pub min_subtotal: OptionalMoney,
    /// The fewest units the lines it applies to must have.
    pub min_quantity: Option<i64>,
    /// When it starts, by the database's clock: `None` is from when it was made.
    pub starts_at: Option<Timestamp>,
    /// When it ends, by the database's clock: `None` is never.
    pub ends_at: Option<Timestamp>,
    /// Whether it's switched off: [`disable`](Self::disable) and [`enable`](Self::enable) set it.
    #[default]
    pub disabled: bool,
    /// Uses in all, of every code: `None` is no limit.
    pub max_uses: Option<i64>,
    /// Its redemptions that are `Reserved` or `Committed`.
    #[default]
    pub uses: i64,
    /// Uses per customer: `None` is no limit, and `1` is once per customer.
    pub max_uses_per_customer: Option<i64>,
    #[default]
    pub combines_with_product: bool,
    #[default]
    pub combines_with_order: bool,
    #[default]
    pub combines_with_shipping: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// A `Code` discount's codes: one, or a bulk discount's many.
    #[has_many]
    pub codes: HasMany<DiscountCode>,
    /// The lines it applies to and, for buy X get Y, the lines that must be bought.
    #[has_many]
    pub items: HasMany<DiscountItem>,
    /// Its uses, by order.
    #[has_many]
    pub redemptions: HasMany<Redemption>,
}

/// A new discount belongs to the current organization, unless the create names one.
impl Hooks for Discount {
    async fn creating(draft: &mut Draft<Self>) -> laravel::Result<()> {
        if draft.get(Self::organization_id).is_none() {
            draft.set(Self::organization_id, current_organization());
        }
        Ok(())
    }
}

impl Discount {
    /// Whether it stacks with a discount of `class`. Two stack when each combines with the
    /// other's.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # fn example(shipping: Discount) {
    /// if shipping.combines_with(DiscountClass::Product) {
    ///     println!("free shipping stacks with a product discount");
    /// }
    /// # }
    /// ```
    #[must_use]
    pub const fn combines_with(&self, class: DiscountClass) -> bool {
        match class {
            DiscountClass::Product => self.combines_with_product,
            DiscountClass::Order => self.combines_with_order,
            DiscountClass::Shipping => self.combines_with_shipping,
        }
    }

    /// Switch it off until [`enable`](Self::enable): its codes are refused as
    /// [`CodeNotFound`](crate::Error::CodeNotFound), as before it starts, and an automatic one
    /// stops applying. A reservation made before still commits within its time.
    ///
    /// ```no_run
    /// # async fn example(mut discount: laravel_discount::Discount) -> laravel::Result<()> {
    /// discount.disable().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn disable(&mut self) -> laravel::Result<()> {
        self.update().disabled(true).await
    }

    /// Switch it back on after [`disable`](Self::disable).
    ///
    /// ```no_run
    /// # async fn example(mut discount: laravel_discount::Discount) -> laravel::Result<()> {
    /// discount.enable().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn enable(&mut self) -> laravel::Result<()> {
        self.update().disabled(false).await
    }
}
