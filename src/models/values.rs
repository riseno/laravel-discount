//! The values a discount's columns hold: money it may not have, and a percent.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use laravel::db::{self, Decode, Nullable, Row, Value};
use laravel::model::FillValue;
use laravel::numeric::Decimal;
use laravel_currency::{Currency, IntoNumeric, Money, Numeric, Rounding};
use serde::{Serialize, Serializer};

/// Money a discount may not have, such as the amount off of a percent off, in two nullable
/// columns: `{field}_amount` and `{field}_currency`. Read it with [`money`](Self::money); its JSON
/// is the money, or `null`.
///
/// ```
/// use laravel_discount::OptionalMoney;
/// use laravel_discount::prelude::*;
///
/// let ten = OptionalMoney::from(Some(Money::of("10.00", "USD")?));
/// assert_eq!(ten.money(), Some(Money::of("10.00", "USD")?));
/// assert_eq!(OptionalMoney::default().money(), None);
/// # Ok::<_, laravel_currency::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, db::Embed)]
pub struct OptionalMoney {
    pub(crate) amount: Option<i64>,
    pub(crate) currency: Option<Currency>,
}

impl OptionalMoney {
    /// The money, or `None`.
    #[must_use]
    pub fn money(self) -> Option<Money> {
        Some(Money {
            amount: self.amount?,
            currency: self.currency?,
        })
    }
}

impl From<Option<Money>> for OptionalMoney {
    fn from(money: Option<Money>) -> Self {
        Self {
            amount: money.map(|money| money.amount),
            currency: money.map(|money| money.currency),
        }
    }
}

impl Serialize for OptionalMoney {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.money().serialize(serializer)
    }
}

impl FillValue<OptionalMoney> for Money {
    async fn fill(self) -> laravel::Result<OptionalMoney> {
        Ok(Some(self).into())
    }
}

impl FillValue<OptionalMoney> for Option<Money> {
    async fn fill(self) -> laravel::Result<OptionalMoney> {
        Ok(self.into())
    }
}

/// A percent off, exactly, or none: `10`, `"12.5"` or a `Decimal`, never a float. A discount's
/// is over 0 and up to 100. It's stored as its decimal text, or `NULL`, and its JSON is that
/// text, such as `"12.5"`, or `null`.
///
/// It's taken once per discount, of the total of the lines the discount applies to, and rounded
/// down to the minor unit, so a customer never gets more than it says: 15% of $9.99 is $1.49.
///
/// ```
/// use laravel_discount::Percent;
///
/// let percent: Percent = "12.5".parse()?;
/// assert_eq!(percent.to_string(), "12.5");
/// assert!(percent.is_some());
/// assert!(!Percent::default().is_some());
/// # Ok::<_, laravel_currency::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Percent(Option<String>);

impl Percent {
    /// The percent `percent`, such as `Percent::of(10)`.
    ///
    /// ```
    /// use laravel_discount::Percent;
    ///
    /// assert_eq!(Percent::of(10).to_string(), "10");
    /// ```
    #[must_use]
    pub fn of(percent: impl Into<Decimal>) -> Self {
        Self(Some(percent.into().normalized().to_string()))
    }

    /// Whether it's a percent, not none.
    ///
    /// ```
    /// use laravel_discount::Percent;
    ///
    /// assert!(Percent::of(15).is_some());
    /// ```
    #[must_use]
    pub const fn is_some(&self) -> bool {
        self.0.is_some()
    }

    /// Whether it's a number over 0 and up to 100, as a discount's must be.
    #[allow(dead_code, reason = "step 2 refuses a percent with it")]
    pub(crate) fn is_valid(&self) -> bool {
        self.0
            .as_deref()
            .and_then(|text| text.parse::<Decimal>().ok())
            .is_some_and(|percent| Decimal::from(0) < percent && percent <= Decimal::from(100))
    }

    /// This percent of `money`, rounded down to the minor unit; none is nothing.
    #[allow(dead_code, reason = "step 3 prices with it")]
    pub(crate) fn of_money(&self, money: Money) -> Result<Money, laravel_currency::Error> {
        if !self.is_some() {
            return Money::zero(money.currency);
        }
        money
            .exact()
            .multiply(self)
            .divide(100)
            .round(Rounding::Down)
    }

    /// `text` as its number, or as it is when it isn't one, for the builder to refuse.
    fn read(text: &str) -> Self {
        text.parse()
            .unwrap_or_else(|_| Self(Some(text.trim().to_owned())))
    }
}

impl FromStr for Percent {
    type Err = laravel_currency::Error;

    /// Decimal text, such as `"12.5"`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.trim().parse::<Decimal>().map(Self::of).map_err(|_| {
            laravel_currency::Error::InvalidNumber {
                text: text.to_owned(),
            }
        })
    }
}

impl fmt::Display for Percent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0.as_deref().unwrap_or_default())
    }
}

impl Serialize for Percent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl IntoNumeric for &Percent {
    fn into_numeric(self) -> Numeric {
        self.0.as_deref().unwrap_or("0").into_numeric()
    }
}

// A percent column is its decimal text, or `NULL` for none.

impl From<Percent> for Value<'_> {
    fn from(percent: Percent) -> Self {
        Value::Text(percent.0.map(Cow::Owned))
    }
}

impl From<&Percent> for Value<'_> {
    fn from(percent: &Percent) -> Self {
        percent.clone().into()
    }
}

impl Nullable for Percent {
    fn null() -> Value<'static> {
        Value::Text(None)
    }
}

impl Decode for Percent {
    const NULLABLE: bool = true;

    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        Ok(Self(Option::<String>::decode(row, index)?))
    }
}

/// Lets `.percent(..)` take decimal text, an integer or a `Decimal`.
macro_rules! into_percent {
    ($($kind:ty => $percent:expr),+ $(,)?) => { $(
        impl From<$kind> for Percent {
            fn from(value: $kind) -> Self {
                let percent: fn($kind) -> Percent = $percent;
                percent(value)
            }
        }

        impl FillValue<Percent> for $kind {
            fn fill(self) -> impl Future<Output = laravel::Result<Percent>> + Send + 'static {
                std::future::ready(Ok(self.into()))
            }
        }
    )+ };
}

into_percent!(
    &str => Percent::read,
    String => |text| Percent::read(&text),
    Decimal => Percent::of,
    i32 => Percent::of,
    i64 => Percent::of,
    u8 => Percent::of,
    u32 => Percent::of,
    u64 => Percent::of,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_percent_is_over_0_up_to_100_and_rounds_down() {
        assert!(Percent::from(100).is_valid());
        assert!(Percent::from("0.5").is_valid());
        assert!(!Percent::from(0).is_valid());
        assert!(!Percent::from("100.01").is_valid());
        assert!(
            !Percent::from("12,5").is_valid(),
            "text that isn't a number is kept, to refuse"
        );
        assert!(!Percent::default().is_valid());
        assert_eq!(Percent::from(" 20.0").to_string(), "20");

        let usd = |amount: &str| Money::of(amount, "USD").unwrap();
        assert_eq!(Percent::of(15).of_money(usd("9.99")).unwrap(), usd("1.49"));
        assert_eq!(
            Percent::from("12.5").of_money(usd("0.07")).unwrap(),
            usd("0.00")
        );
        assert_eq!(
            Percent::of(100).of_money(usd("19.99")).unwrap(),
            usd("19.99")
        );
        assert_eq!(
            Percent::default().of_money(usd("19.99")).unwrap(),
            usd("0.00")
        );

        assert_eq!(serde_json::to_string(&Percent::default()).unwrap(), "null");
        assert_eq!(serde_json::to_string(&Percent::of(20)).unwrap(), r#""20""#);
    }
}
