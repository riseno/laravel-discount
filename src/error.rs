use laravel::errors::Status;
use laravel_currency::{Currency, Money};
use serde::Serialize;
use serde_json::{Value, json};

/// Why a discount wasn't applied, reserved or saved. Its `Display` is for the developer, and says
/// what to do next in code; [`message`](Self::message) is for the customer, in plain words, and
/// names the code (or an automatic discount's title); [`code`](Self::code) names the refusal for a
/// client.
///
/// The package's async calls return a `laravel::Error` that carries it. Returned from a handler
/// with `?`, a code the basket can't have answers `422`, a limit or a combination that's reached
/// `409`, another organization's discount `404`, and a setting that's wrong `500`. A request that
/// expects JSON gets `{"message": .., "error": .., ..}`: the plain message, the code, and the
/// refusal's fields, and the developer's message is logged at `debug`. [`DiscountError`] checks
/// which it is, and [`Error::from_laravel`] gets it back to match on its fields:
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example(basket: Basket) -> laravel::Result<()> {
/// match Discount::apply("SUMMER10", &basket).await {
///     Ok(pricing) => { /* show pricing.total */ }
///     Err(error) if error.is_expired() => { /* say the sale is over */ }
///     Err(error) => return Err(error),
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Status, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Error {
    /// No discount in the organization has the code.
    #[error(
        "No discount has the code `{code}`, so it wasn't applied: check the spelling, or make one with Discount::code(..).create()"
    )]
    #[status(422)]
    CodeNotFound { code: String },

    /// The discount's `starts_at` is later than the database's clock.
    #[error(
        "{code} hasn't started, so it wasn't applied: wait for its starts_at, or move it with discount.update().starts_at(..)"
    )]
    #[status(422)]
    NotStarted { code: String },

    /// The discount's `ends_at` has passed by the database's clock.
    #[error(
        "{code} has ended, so it wasn't applied: take it off the basket, or extend it with discount.update().ends_at(..)"
    )]
    #[status(422)]
    Expired { code: String },

    /// The discount has a per-customer limit, and the basket has no customer to count it for.
    #[error(
        "{code} has a limit per customer and the basket has none, so it wasn't applied: give one with basket.customer(user.id)"
    )]
    #[status(422)]
    CustomerRequired { code: String },

    /// The lines the discount applies to cost less than its `min_subtotal`.
    #[error(
        "{code} needs {minimum} or more on the lines it applies to, so it wasn't applied: add to the basket, or lower .min_subtotal(..)"
    )]
    #[status(422)]
    MinimumSubtotal { code: String, minimum: Money },

    /// The lines the discount applies to have fewer units than its `min_quantity`.
    #[error(
        "{code} needs {minimum} or more units of the lines it applies to, so it wasn't applied: add to the basket, or lower .min_quantity(..)"
    )]
    #[status(422)]
    MinimumQuantity { code: String, minimum: i64 },

    /// No line of the basket matches the discount's items.
    #[error(
        "{code} applies to no line of the basket, so it wasn't applied: compare discount.items() with the lines' ids and tags"
    )]
    #[status(422)]
    NoQualifyingItems { code: String },

    /// The discount's amount or minimum is in another currency than the basket.
    #[error(
        "{code} is in {currency} and the basket isn't, so it wasn't applied: make a discount for each currency"
    )]
    #[status(422)]
    WrongCurrency { code: String, currency: Currency },

    /// The discount holds for the basket but takes nothing off it, such as buy X get Y without a
    /// full set, or a percent of lines the discounts before it took to zero.
    #[error(
        "{code} takes nothing off the basket, so it wasn't applied: buy X get Y needs a full set of .buy(..) and .get(..) units, and the other kinds need lines that still cost something"
    )]
    #[status(422)]
    NothingOff { code: String },

    /// The discount, or its code, has no uses left: `max_uses` are reserved or committed.
    #[error(
        "{code} has no uses left, so it wasn't applied and nothing was reserved: raise .max_uses(..), or take it off the basket"
    )]
    #[status(409)]
    UsedUp { code: String },

    /// The basket's customer has used the discount as often as `max_uses_per_customer` allows.
    #[error(
        "The customer has used {code} as often as it allows, so it wasn't applied and nothing was reserved: take it off the basket"
    )]
    #[status(409)]
    AlreadyUsed { code: String },

    /// The discount doesn't stack with `with`, which was chosen first: it saves more.
    #[error(
        "{code} doesn't combine with {with}, which saves more, so it wasn't applied: give each .combines_with(..) the other's class to stack them"
    )]
    #[status(409)]
    DoesntCombine { code: String, with: String },

    /// The reservation's time ran out before it was committed. Nothing was committed.
    #[error(
        "The reservation of {code} ran out of time, so nothing was committed: price the basket again and reserve it with order.reserve_discounts(&pricing)"
    )]
    #[status(409)]
    ReservationExpired { code: String },

    /// Another discount in the organization has the code, in any case.
    #[error("Another discount has the code `{code}`, so nothing was saved: give this one its own")]
    #[status(409)]
    CodeTaken { code: String },

    /// An organization is current, and the discount is another's: as far as this organization
    /// knows, it doesn't exist. Nothing changed.
    #[error(
        "Discount {discount_id} is another organization's, so nothing changed: load the current one's, such as with Discount::find_by_code(..), or call this with no organization current"
    )]
    #[status(404)]
    NotInOrganization { discount_id: i64 },

    /// An argument isn't one the call can take. `reason` says what to fix in a customer's words,
    /// such as "A percent must be over 0 and up to 100.", and is the `message` a JSON client gets;
    /// `message` says it for the developer, naming the call.
    ///
    /// ```
    /// use laravel_discount::Error;
    ///
    /// let error = Error::Invalid {
    ///     reason: "A percent must be over 0 and up to 100.".into(),
    ///     message: ".percent(120) is over 100: give a percent over 0 and up to 100".into(),
    /// };
    /// assert_eq!(error.message(), "A percent must be over 0 and up to 100.");
    /// ```
    #[error("{message}")]
    #[status(422)]
    Invalid {
        #[serde(skip)]
        reason: String,
        message: String,
    },

    /// A setting isn't one the package can work with, as `message` says.
    #[error("{setting} {message}")]
    #[status(500)]
    Config { setting: String, message: String },

    /// Money was refused by laravel-currency, as its message says.
    #[error(transparent)]
    #[status(422)]
    #[serde(skip)]
    Money(#[from] laravel_currency::Error),
}

impl Error {
    /// The error of a setting that's wrong, as `message` says.
    pub(crate) fn config(setting: &str, message: impl Into<String>) -> Self {
        Self::Config {
            setting: setting.to_owned(),
            message: message.into(),
        }
    }

    /// The error of an argument that's wrong: `reason` for the customer, `message` for the
    /// developer.
    pub(crate) fn invalid(reason: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Invalid {
            reason: reason.into(),
            message: message.into(),
        }
    }

    /// What to tell the customer, in plain words that name the code: no code, unlike the
    /// developer's `Display`. It's the `message` a JSON client gets.
    ///
    /// ```
    /// use laravel_discount::Error;
    ///
    /// let ended = Error::Expired { code: "SUMMER10".into() };
    /// assert_eq!(ended.message(), "SUMMER10 has ended.");
    /// assert!(ended.to_string().contains("ends_at"));
    /// ```
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::CodeNotFound { code } => format!("{code} isn't a valid code."),
            Self::NotStarted { code } => format!("{code} hasn't started yet."),
            Self::Expired { code } => format!("{code} has ended."),
            Self::CustomerRequired { code } => format!("Sign in to use {code}."),
            Self::MinimumSubtotal { code, minimum } => {
                format!("Spend {} or more to use {code}.", minimum.format())
            }
            Self::MinimumQuantity { code, minimum } => {
                format!("Add {minimum} or more items to use {code}.")
            }
            Self::NoQualifyingItems { code } => {
                format!("{code} doesn't apply to anything in your cart.")
            }
            Self::WrongCurrency { code, currency } => {
                format!("{code} can only be used when paying in {currency}.")
            }
            Self::NothingOff { code } => format!("{code} takes nothing off your cart yet."),
            Self::UsedUp { code } => format!("{code} has been used up."),
            Self::AlreadyUsed { code } => format!("You've already used {code}."),
            Self::DoesntCombine { code, with } => format!("{code} can't be combined with {with}."),
            Self::ReservationExpired { code } => {
                format!("{code} was kept for too long: check out again to use it.")
            }
            Self::CodeTaken { code } => format!("Another discount has the code {code}."),
            Self::NotInOrganization { .. } => "This discount doesn't exist.".to_owned(),
            Self::Invalid { reason, .. } => reason.clone(),
            Self::Config { .. } => "Discounts aren't set up right yet.".to_owned(),
            Self::Money(error) => error.to_string(),
        }
    }

    /// The body a JSON client gets: the plain [`message`](Self::message), the
    /// [`code`](Self::code) as `error`, and the refusal's fields but a `message` of its own,
    /// which the plain message says.
    pub(crate) fn body(&self) -> Value {
        let mut body = json!({ "message": self.message(), "error": self.code() });
        if let Ok(Value::Object(tagged)) = serde_json::to_value(self)
            && let Some((_, Value::Object(fields))) = tagged.into_iter().next()
        {
            for (field, value) in fields {
                if field != "message" {
                    body[field] = value;
                }
            }
        }
        body
    }

    /// The package's error inside a `laravel::Error`, as the async calls return it.
    ///
    /// ```
    /// use laravel_discount::Error;
    ///
    /// let error: laravel::Error = Error::UsedUp { code: "SUMMER10".into() }.into();
    ///
    /// assert!(matches!(Error::from_laravel(&error), Some(Error::UsedUp { .. })));
    /// ```
    #[must_use]
    pub fn from_laravel(error: &laravel::Error) -> Option<&Self> {
        error.downcast_ref::<Self>()
    }
}

/// The checks of [`DiscountError`], one per variant, each with its doc comment and example.
macro_rules! checks {
    ($($method:ident => $variant:ident,)*) => {
        /// Checks on a `laravel::Error` for each refusal, so the common case needs no `match`:
        /// `error.is_used_up()`. It's in the prelude. [`Error::from_laravel`] gets the refusal
        /// back, to match on its fields.
        ///
        /// ```no_run
        /// use laravel_discount::prelude::*;
        ///
        /// # async fn example(basket: Basket) -> laravel::Result<()> {
        /// match Discount::apply("SUMMER10", &basket).await {
        ///     Err(error) if error.is_code_not_found() => { /* ask them to check the code */ }
        ///     result => { result?; }
        /// }
        /// # Ok(()) }
        /// ```
        pub trait DiscountError {
            $(
                #[doc = concat!("Whether this is [`Error::", stringify!($variant), "`].")]
                ///
                /// ```
                /// use laravel_discount::prelude::*;
                ///
                #[doc = concat!("fn refused(error: &laravel::Error) -> bool {\n    error.", stringify!($method), "()\n}")]
                /// ```
                fn $method(&self) -> bool;
            )*
        }

        impl Error {
            /// The refusal's name for a client, as JSON's `error` gives it: its variant in snake
            /// case, as its check has it, such as `used_up` for
            /// [`is_used_up`](DiscountError::is_used_up).
            ///
            /// ```
            /// use laravel_discount::Error;
            ///
            /// assert_eq!(Error::CodeTaken { code: "SUMMER10".into() }.code(), "code_taken");
            /// ```
            #[must_use]
            pub fn code(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => &stringify!($method)[3..],)*
                }
            }
        }

        impl DiscountError for laravel::Error {
            $(
                fn $method(&self) -> bool {
                    matches!(self.downcast_ref(), Some(Error::$variant { .. }))
                }
            )*
        }
    };
}

checks! {
    is_code_not_found => CodeNotFound,
    is_not_started => NotStarted,
    is_expired => Expired,
    is_customer_required => CustomerRequired,
    is_minimum_subtotal => MinimumSubtotal,
    is_minimum_quantity => MinimumQuantity,
    is_no_qualifying_items => NoQualifyingItems,
    is_wrong_currency => WrongCurrency,
    is_nothing_off => NothingOff,
    is_used_up => UsedUp,
    is_already_used => AlreadyUsed,
    is_doesnt_combine => DoesntCombine,
    is_reservation_expired => ReservationExpired,
    is_code_taken => CodeTaken,
    is_not_in_organization => NotInOrganization,
    is_invalid => Invalid,
    is_config => Config,
    is_money => Money,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_json_clients_a_code_a_plain_message_and_the_fields() {
        let short = Error::MinimumSubtotal {
            code: "TENOFF".into(),
            minimum: Money::of("50.00", "USD").unwrap(),
        };
        assert_eq!(
            short.body(),
            json!({
                "message": "Spend $50.00 or more to use TENOFF.",
                "error": "minimum_subtotal",
                "code": "TENOFF",
                "minimum": { "amount": 5000, "currency": "USD" },
            })
        );
        assert!(short.to_string().contains("50.00 USD"));

        assert_eq!(
            Error::WrongCurrency {
                code: "TENOFF".into(),
                currency: Currency::of("USD").unwrap()
            }
            .body()["currency"],
            "USD"
        );
        assert_eq!(
            Error::invalid(
                "A percent must be over 0 and up to 100.",
                ".percent(120) is over 100: give a percent over 0 and up to 100"
            )
            .body(),
            json!({ "message": "A percent must be over 0 and up to 100.", "error": "invalid" }),
            "the customer is told why, and the developer's message stays in the log"
        );
        assert_eq!(
            Error::NotInOrganization { discount_id: 4 }.body(),
            json!({ "message": "This discount doesn't exist.", "error": "not_in_organization", "discount_id": 4 })
        );
        assert_eq!(
            Error::DoesntCombine {
                code: "SUMMER10".into(),
                with: "Summer sale".into()
            }
            .message(),
            "SUMMER10 can't be combined with Summer sale."
        );
        assert_eq!(
            Error::NothingOff {
                code: "HATS".into()
            }
            .body(),
            json!({ "message": "HATS takes nothing off your cart yet.", "error": "nothing_off", "code": "HATS" })
        );
        assert_eq!(
            Error::ReservationExpired { code: "X".into() }.code(),
            "reservation_expired"
        );

        let money = Error::Money(laravel_currency::Error::Overflow).body();
        assert_eq!(money["error"], "money");
        assert!(money["message"].as_str().unwrap().contains("too large"));
    }
}
