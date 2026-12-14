//! `Discount::price` and `Discount::apply`: the discounts a basket can have by the database's
//! clock and limits, chosen and taken off with `crate::rules`. Pricing reads and never writes,
//! so its limits are a hint: reserving a use is what claims one.

use std::collections::HashSet;

use laravel::db::{self, col};

use crate::models::code::normalize;
use crate::redemption::clock;
use crate::rules::{Candidate, choose};
use crate::{
    Basket, Discount, DiscountCode, DiscountItem, DiscountMethod, Error, Pricing, Rejected,
};

impl Discount {
    /// Price `basket` with its organization's automatic discounts and the basket's codes: each
    /// discount switched on and in its window, with uses left and its conditions met, the ones
    /// that save most and combine taken off line by line. A code the basket can't have is in
    /// [`rejected`](Pricing::rejected), with why; an automatic one is left out silently.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example(basket: Basket) -> laravel::Result<()> {
    /// let pricing = Discount::price(&basket).await?;
    /// for rejected in &pricing.rejected {
    ///     println!("{}: {}", rejected.code, rejected.error.message());
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a basket it can't price, such as a line in another currency, and
    /// the database's error.
    pub async fn price(basket: impl Into<Basket>) -> laravel::Result<Pricing> {
        let basket = basket.into();
        let (mut pricing, held) = Self::candidates(&basket).await?;
        choose(&basket, &mut pricing, held)?;
        Ok(pricing)
    }

    /// `basket` at full price with the codes it can't have refused, and the discounts it can.
    async fn candidates(basket: &Basket) -> laravel::Result<(Pricing, Vec<Candidate>)> {
        let mut pricing = Pricing::of(basket)?;
        let organization_id = basket.organization_id();
        let mut candidates: Vec<Candidate> = Self::query()
            .filter(
                Self::organization_id.eq(organization_id)
                    & Self::method.eq(DiscountMethod::Automatic),
            )
            .get()
            .await?
            .into_iter()
            .map(|discount| Candidate {
                discount,
                code: None,
                items: Vec::new(),
            })
            .collect();
        let mut seen = HashSet::new();
        let entered: Vec<&str> = basket
            .codes
            .iter()
            .map(String::as_str)
            .filter(|entered| seen.insert(normalize(entered)))
            .collect();
        let mut found = DiscountCode::find_all_in(organization_id, entered.iter().copied()).await?;
        for entered in entered {
            match found.remove(&normalize(entered)) {
                Some((row, discount)) => candidates.push(Candidate {
                    discount,
                    code: Some((entered.to_owned(), row)),
                    items: Vec::new(),
                }),
                None => pricing.rejected.push(Rejected {
                    code: entered.to_owned(),
                    error: Error::CodeNotFound {
                        code: normalize(entered),
                    },
                }),
            }
        }
        if candidates.is_empty() {
            return Ok((pricing, candidates));
        }

        let ids: Vec<i64> = candidates.iter().map(|c| c.discount.id).collect();
        let ids_where = async |condition| {
            db::table("discounts")
                .filter(col("id").is_in(ids.clone()) & condition)
                .pluck::<i64>("id")
                .await
        };
        let window = Window {
            not_started: ids_where(col("starts_at").gt(clock::now()?)).await?,
            expired: ids_where(col("ends_at").le(clock::now()?)).await?,
        };
        let items = DiscountItem::query()
            .filter(DiscountItem::discount_id.is_in(ids))
            .get()
            .await?;
        let mut held = Vec::new();
        for mut candidate in candidates {
            candidate.items = items
                .iter()
                .filter(|row| row.discount_id == candidate.discount.id)
                .cloned()
                .collect();
            match refusal(&candidate, basket, &window).await? {
                None => held.push(candidate),
                Some(error) => candidate.reject(&mut pricing, |_| error),
            }
        }
        Ok((pricing, held))
    }

    /// Price `basket` with `code` added, as [`price`](Self::price) does, or say why the basket
    /// can't have it. Other codes the basket can't have stay in
    /// [`rejected`](Pricing::rejected), and [`displaced`](Pricing::displaced) names the ones
    /// that applied without `code` and don't with it.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example(basket: Basket) -> laravel::Result<()> {
    /// match Discount::apply("tenoff", &basket).await {
    ///     Ok(pricing) => {
    ///         for code in pricing.displaced() {
    ///             println!("TENOFF applied, {code} removed");
    ///         }
    ///     }
    ///     Err(error) if error.is_expired() => { /* say the sale is over */ }
    ///     Err(error) => return Err(error),
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// Why the basket can't have `code`, such as [`Error::CodeNotFound`], [`Error::Expired`],
    /// [`Error::UsedUp`] or [`Error::DoesntCombine`], and [`price`](Self::price)'s errors.
    pub async fn apply(
        code: impl Into<String>,
        basket: impl Into<Basket>,
    ) -> laravel::Result<Pricing> {
        let code = code.into();
        let new = normalize(&code);
        let basket = basket.into();
        let had = basket.codes.iter().any(|entered| normalize(entered) == new);
        let basket = basket.code(code);
        let (mut pricing, held) = Self::candidates(&basket).await?;
        // The basket as it was: without the new code, or as it is when it had the code
        let mut without = pricing.clone();
        let others = (held.iter())
            .filter(|candidate| {
                had || candidate
                    .code
                    .as_ref()
                    .is_none_or(|(_, row)| row.code != new)
            })
            .cloned()
            .collect();
        choose(&basket, &mut pricing, held)?;
        if let Some(rejected) = (pricing.rejected.iter()).find(|r| normalize(&r.code) == new) {
            return Err(rejected.error.clone().into());
        }
        choose(&basket, &mut without, others)?;
        pricing.displaced = (without.applied.into_iter())
            .filter_map(|applied| applied.code)
            .filter(|code| {
                !pricing
                    .applied
                    .iter()
                    .any(|a| a.code.as_ref() == Some(code))
            })
            .collect();
        Ok(pricing)
    }
}

/// The candidates out of their window, by the database's clock. A code that hasn't started is
/// refused as one that doesn't exist, so a guess can't find next week's sale.
struct Window {
    not_started: Vec<i64>,
    expired: Vec<i64>,
}

/// Why `basket` can't have `candidate`, checked in the order a customer fixes them: its window,
/// its uses, the customer's, then its conditions.
async fn refusal(
    candidate: &Candidate,
    basket: &Basket,
    window: &Window,
) -> laravel::Result<Option<Error>> {
    let discount = &candidate.discount;
    let code = candidate.name().to_owned();
    if discount.disabled || window.not_started.contains(&discount.id) {
        return Ok(Some(Error::CodeNotFound { code }));
    }
    if window.expired.contains(&discount.id) {
        return Ok(Some(Error::Expired { code }));
    }
    let used_up = |uses, max_uses: Option<i64>| max_uses.is_some_and(|max| uses >= max);
    if used_up(discount.uses, discount.max_uses)
        || (candidate.code.as_ref()).is_some_and(|(_, row)| used_up(row.uses, row.max_uses))
    {
        return Ok(Some(Error::UsedUp { code }));
    }
    if let Some(max) = discount.max_uses_per_customer {
        let Some(customer) = &basket.customer else {
            return Ok(Some(Error::CustomerRequired { code }));
        };
        let uses = db::table("discount_customer_uses")
            .filter(col("discount_id").eq(discount.id) & col("customer").eq(customer.as_str()))
            .value::<i64>("uses")
            .await?;
        if uses.unwrap_or(0) >= max {
            return Ok(Some(Error::AlreadyUsed { code }));
        }
    }
    Ok(candidate.holds(basket).err())
}
