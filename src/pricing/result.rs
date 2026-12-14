use laravel_currency::Money;
use serde::{Serialize, Serializer};

use crate::{Basket, DiscountClass, DiscountKind, Error, Line};

/// What pricing a basket gives back: each line's discounts and total, each discount applied, and
/// each code refused with the reason a customer can read. Every amount is whole minor units, and
/// it adds up exactly: the lines' discounts to each discount's amount, and those to `discount`.
///
/// It's `Serialize`, for a cart page; it isn't `Deserialize`, so an order reserves the pricing
/// the server computed, never one a client sent.
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example(basket: Basket) -> laravel::Result<()> {
/// let pricing = Discount::price(&basket).await?;
/// println!("{} off, {} to pay", pricing.discount, pricing.total);
/// for refused in &pricing.rejected {
///     println!("{}: {}", refused.code, refused.error.message());
/// }
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Pricing {
    /// What the lines cost before any discount.
    pub subtotal: Money,
    /// What the discounts take off in all.
    pub discount: Money,
    /// `subtotal - discount`, never below zero.
    pub total: Money,
    /// Whether a free shipping discount applied, so the cart charges no shipping.
    pub free_shipping: bool,
    /// The lines, in the basket's order.
    pub lines: Vec<PricedLine>,
    /// The discounts applied, in the order they were.
    pub applied: Vec<Applied>,
    /// The basket's codes that didn't apply, and why.
    pub rejected: Vec<Rejected>,
    /// The basket's customer.
    pub customer: Option<String>,
    /// What [`displaced`](Self::displaced) gives.
    pub(crate) displaced: Vec<String>,
    /// The organization whose discounts it looked at.
    #[serde(skip)]
    pub(crate) organization_id: i64,
}

/// A line of a [`Pricing`]: what it cost, what each discount took off it, and what's left.
///
/// ```no_run
/// # fn example(pricing: laravel_discount::Pricing) {
/// for line in &pricing.lines {
///     println!("{} x{}: {} (was {})", line.id, line.quantity, line.total, line.subtotal);
/// }
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PricedLine {
    /// The basket line's id.
    pub id: String,
    pub quantity: i64,
    /// The price of one.
    pub unit: Money,
    /// `unit` times `quantity`.
    pub subtotal: Money,
    /// What the discounts take off it in all.
    pub discount: Money,
    /// `subtotal - discount`, never below zero.
    pub total: Money,
    /// What each discount takes off it, in the order they were applied.
    pub discounts: Vec<LineDiscount>,
}

/// What one discount takes off one line.
///
/// ```no_run
/// # fn example(line: laravel_discount::PricedLine) {
/// for share in &line.discounts {
///     println!("discount {} takes {} off", share.discount_id, share.amount);
/// }
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct LineDiscount {
    pub discount_id: i64,
    pub amount: Money,
}

/// A discount a [`Pricing`] applied, and what it took off in all: the sum of its lines'
/// [`LineDiscount`]s, or zero for free shipping.
///
/// ```no_run
/// # fn example(pricing: laravel_discount::Pricing) {
/// for applied in &pricing.applied {
///     println!("{}: -{}", applied.title, applied.amount);
/// }
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Applied {
    pub discount_id: i64,
    /// The code as stored, upper case, or `None` for an automatic discount.
    pub code: Option<String>,
    pub code_id: Option<i64>,
    /// What a customer sees: the discount's title.
    pub title: String,
    pub kind: DiscountKind,
    pub class: DiscountClass,
    pub amount: Money,
}

/// A code of the basket that didn't apply, and why. Its JSON is the error's, as a refused
/// request's is, with the code: `{"code", "error", "message", ..}`.
///
/// ```no_run
/// # fn example(pricing: laravel_discount::Pricing) {
/// for refused in &pricing.rejected {
///     println!("{}: {}", refused.code, refused.error.message());
/// }
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rejected {
    /// The code as the basket has it.
    pub code: String,
    pub error: Error,
}

impl Serialize for Rejected {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut body = self.error.body();
        body["code"] = self.code.clone().into();
        body.serialize(serializer)
    }
}

impl PricedLine {
    fn of(line: &Line) -> Result<Self, Error> {
        let subtotal = line.unit.times(line.quantity)?;
        Ok(Self {
            id: line.id.clone(),
            quantity: line.quantity,
            unit: line.unit,
            subtotal,
            discount: Money::zero(line.unit.currency)?,
            total: subtotal,
            discounts: Vec::new(),
        })
    }
}

impl Pricing {
    /// The codes [`Discount::apply`](crate::Discount::apply) pushed out: the basket's that applied
    /// without the code it added and don't with it, as stored, upper case. Each is in
    /// [`rejected`](Self::rejected) with why, such as [`Error::DoesntCombine`]. It's empty from
    /// [`price`](crate::Discount::price), and when the basket had the code. The JSON has it as
    /// `displaced`.
    ///
    /// ```no_run
    /// # fn example(pricing: laravel_discount::Pricing) {
    /// for code in pricing.displaced() {
    ///     println!("{code} removed");
    /// }
    /// # }
    /// ```
    #[must_use]
    pub fn displaced(&self) -> &[String] {
        &self.displaced
    }

    /// The basket at full price, with no discount: [`Error::Invalid`] for a line it can't
    /// price.
    pub(crate) fn of(basket: &Basket) -> Result<Self, Error> {
        basket.check()?;
        let lines = basket
            .lines
            .iter()
            .map(PricedLine::of)
            .collect::<Result<Vec<_>, _>>()?;
        let zero = Money::zero(basket.currency)?;
        let subtotal = lines
            .iter()
            .try_fold(zero, |total, line| total.add(line.subtotal))?;
        Ok(Self {
            subtotal,
            discount: zero,
            total: subtotal,
            free_shipping: false,
            lines,
            applied: Vec::new(),
            rejected: Vec::new(),
            customer: basket.customer.clone(),
            displaced: Vec::new(),
            organization_id: basket.organization_id(),
        })
    }

    /// Take `applied` off, `shares[i]` from line `i`, as [`split`](super::split) gives them: its
    /// amount is their sum, and free shipping sets `free_shipping`.
    pub(crate) fn take(&mut self, mut applied: Applied, shares: &[Money]) -> Result<(), Error> {
        debug_assert_eq!(shares.len(), self.lines.len(), "a share for each line");
        let mut amount = Money::zero(self.subtotal.currency)?;
        for (line, &share) in self.lines.iter_mut().zip(shares) {
            if share.is_zero() {
                continue;
            }
            line.discount = line.discount.add(share)?;
            line.total = line.total.subtract(share)?;
            line.discounts.push(LineDiscount {
                discount_id: applied.discount_id,
                amount: share,
            });
            amount = amount.add(share)?;
        }
        self.discount = self.discount.add(amount)?;
        self.total = self.total.subtract(amount)?;
        self.free_shipping |= applied.kind == DiscountKind::FreeShipping;
        applied.amount = amount;
        self.applied.push(applied);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use laravel_currency::Currency;
    use serde_json::json;

    use super::*;
    use crate::pricing::split;

    fn usd(amount: &str) -> Money {
        Money::of(amount, "USD").unwrap()
    }

    fn applied(discount_id: i64, kind: DiscountKind) -> Applied {
        Applied {
            discount_id,
            code: None,
            code_id: None,
            title: "Summer sale".into(),
            kind,
            class: DiscountClass::Order,
            amount: usd("0.00"),
        }
    }

    #[test]
    fn every_cent_is_on_a_line_and_a_discount() {
        let basket = Basket::new(Currency::of("USD").unwrap())
            .line(Line::new("SHIRT", 3, usd("19.99")))
            .line(Line::new("MUG", 1, usd("5.01")));
        let mut pricing = Pricing::of(&basket).unwrap();
        assert_eq!(pricing.subtotal, usd("64.98"));

        for (id, amount) in [(1, "10.00"), (2, "0.01"), (3, "100.00")] {
            let costs: Vec<Money> = pricing.lines.iter().map(|line| line.total).collect();
            let shares = split(usd(amount), &costs).unwrap();
            pricing
                .take(applied(id, DiscountKind::AmountOff), &shares)
                .unwrap();
        }
        pricing
            .take(applied(4, DiscountKind::FreeShipping), &[usd("0.00"); 2])
            .unwrap();

        assert_eq!(
            pricing.discount,
            usd("64.98"),
            "the third is capped at what's left"
        );
        assert_eq!(pricing.total, usd("0.00"));
        assert!(pricing.free_shipping);
        let amounts: Vec<Money> = pricing
            .applied
            .iter()
            .map(|applied| applied.amount)
            .collect();
        assert_eq!(
            amounts,
            [usd("10.00"), usd("0.01"), usd("54.97"), usd("0.00")]
        );
        for line in &pricing.lines {
            let shares: Vec<Money> = line.discounts.iter().map(|share| share.amount).collect();
            assert_eq!(Money::sum(&shares).unwrap(), line.discount);
            assert_eq!(line.subtotal.subtract(line.discount).unwrap(), line.total);
        }
    }

    #[test]
    fn a_line_it_cant_price_is_refused() {
        let usd_basket = || Basket::new(Currency::of("USD").unwrap());
        for basket in [
            usd_basket().line(Line::new("SHIRT", 0, usd("19.99"))),
            usd_basket().line(Line::new("SHIRT", 1_000_000_001_usize, usd("19.99"))),
            usd_basket().line(Line::new("SHIRT", u64::MAX, usd("19.99"))),
            usd_basket().line(Line::new("SHIRT", 1, Money::of("19.99", "EUR").unwrap())),
            usd_basket().line(Line::new("SHIRT", 1, usd("-1.00"))),
        ] {
            assert!(matches!(Pricing::of(&basket), Err(Error::Invalid { .. })));
        }
        assert_eq!(Pricing::of(&usd_basket()).unwrap().total, usd("0.00"));
        let most = usd_basket().line(Line::new("SHIRT", 1_000_000_000_u32, usd("0.01")));
        assert_eq!(Pricing::of(&most).unwrap().total, usd("10000000.00"));
    }

    #[test]
    fn a_rejected_code_reads_as_a_refused_request() {
        let rejected = Rejected {
            code: "summer10".into(),
            error: Error::Expired {
                code: "SUMMER10".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&rejected).unwrap(),
            json!({ "code": "summer10", "error": "expired", "message": "SUMMER10 has ended." })
        );
    }
}
