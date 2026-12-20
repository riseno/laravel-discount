//! Redemption: an order reserves the discounts its pricing applied, commits them when it's paid,
//! and releases them when it's cancelled. Every transaction takes its order's row first, then its
//! discounts' rows in id order, so reserves, commits, releases and sweeps of one order or one
//! discount queue rather than deadlock; and every status change is one conditional update, so a
//! use comes back once.

use std::future::IntoFuture;
use std::pin::Pin;

use laravel::db::{self, Builder, Driver, col, values};
use laravel::time::ExactDuration;

use crate::events::outbox;
use crate::integrations::organization::{check_in, current_organization};
use crate::models::source::Source;
use crate::pricing::check_customer;
use crate::redemption::clock;
use crate::redemption::config::{DiscountConfig, LONGEST_RESERVATION};
use crate::{
    Applied, Discount, DiscountMethod, DiscountRedeemed, DiscountReleased, Error, Pricing,
    Redemption, RedemptionStatus, ReleaseReason,
};

const ATTEMPTS: u32 = 5;
const DISCOUNTS: &str = "discounts";
const CODES: &str = "discount_codes";
const CUSTOMER_USES: &str = "discount_customer_uses";
const REDEMPTIONS: &str = "discount_redemptions";
const SOURCES: &str = "discount_sources";
/// How many discounts the sweep takes at a time, and how many reservations of each.
const BATCH: u64 = 100;

impl Discount {
    /// Expire the reservations whose time is up, giving their uses back: what `discount:sweep`
    /// runs every minute. Safe on every server at once: each reservation expires once. Returns
    /// how many expired.
    ///
    /// ```no_run
    /// use laravel_discount::Discount;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let expired = Discount::sweep().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// The database's, when it can't be reached.
    pub async fn sweep() -> laravel::Result<u64> {
        let mut expired = 0;
        loop {
            let discounts: Vec<i64> = db::table(REDEMPTIONS)
                .distinct()
                .filter(col("status").eq(RedemptionStatus::Reserved))
                .filter(col("expires_at").le(clock::now()?))
                .order_by("discount_id")
                .limit(BATCH)
                .pluck("discount_id")
                .await?;
            let mut batch = 0;
            for discount in discounts {
                batch += db::transaction_with_attempts(ATTEMPTS, async move |tx| {
                    // SQLite has no rows to skip, and a read before the first write would leave
                    // that write refused once another sweep writes: it takes the one write lock.
                    if tx.driver() == Driver::Sqlite {
                        lock(&[discount]).await?;
                    } else if Discount::query()
                        .filter(Discount::id.eq(discount))
                        .lock_for_update()
                        .skip_locked()
                        .first()
                        .await?
                        .is_none()
                    {
                        return Ok(0);
                    }
                    let reservations = Redemption::query()
                        .filter(
                            Redemption::discount_id.eq(discount)
                                & Redemption::status.eq(RedemptionStatus::Reserved),
                        )
                        .filter(col("expires_at").le(clock::now()?))
                        .oldest(Redemption::id)
                        .limit(BATCH);
                    let mut expired = 0;
                    for redemption in latest(reservations)?.get().await? {
                        if give_back(&redemption, ReleaseReason::Expired).await? {
                            expired += 1;
                        }
                    }
                    Ok(expired)
                })
                .await?;
            }
            if batch == 0 {
                return Ok(expired);
            }
            expired += batch;
        }
    }
}

impl Redemption {
    /// Commit, or release, every redemption `source` holds, in one transaction: what
    /// `commit_discounts` and `release_discounts` run. Returns the ones that are `status` now;
    /// none is `Ok(vec![])`. A commit is refused while a reservation the sweep expired is the
    /// newest of its discount.
    pub(crate) async fn end_all(
        source: Source,
        status: RedemptionStatus,
    ) -> laravel::Result<Vec<Self>> {
        db::transaction_with_attempts(ATTEMPTS, async move |_| {
            take(&source).await?;
            let discounts = source.history().pluck(Self::discount_id).await?;
            if discounts.is_empty() {
                return Ok(vec![]);
            }
            lock(&discounts).await?;
            if status == RedemptionStatus::Committed
                && let Some(lapsed) = lapsed(&source).await?.first()
            {
                return Err(Error::ReservationExpired {
                    code: name(lapsed).await?,
                }
                .into());
            }
            let live = source
                .redemptions()
                .filter(Self::discount_id.is_in(discounts))
                .order_by("discount_id");
            let mut ended = Vec::new();
            for redemption in latest(live)?.get().await? {
                let done = if status == RedemptionStatus::Committed {
                    redemption.status == RedemptionStatus::Committed || commit(&redemption).await?
                } else {
                    give_back(&redemption, ReleaseReason::Released).await?
                };
                if done {
                    ended.push(redemption.id);
                } else if status == RedemptionStatus::Committed {
                    return Err(Error::ReservationExpired {
                        code: name(&redemption).await?,
                    }
                    .into());
                }
            }
            latest(
                Self::query()
                    .filter(Self::id.is_in(ended))
                    .order_by("discount_id"),
            )?
            .get()
            .await
        })
        .await
    }
}

/// A reservation of the discounts a [`Pricing`] applied, for an order, made when it's awaited: to
/// the order's [`Redemption`]s.
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example(order: impl RedeemsDiscounts, pricing: Pricing) -> laravel::Result<()> {
/// let reservation = order.reserve_discounts(&pricing).expires_in(1.hours());
/// let redemptions = reservation.await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a reservation does nothing until it's awaited"]
pub struct PendingReservation {
    source: Source,
    pricing: Pricing,
    expires_in: Option<ExactDuration>,
}

impl PendingReservation {
    pub(crate) fn new(source: Source, pricing: &Pricing) -> Self {
        Self {
            source,
            pricing: pricing.clone(),
            expires_in: None,
        }
    }

    /// How long the uses are kept for the order to be paid; by default
    /// `DISCOUNT_RESERVE_MINUTES`, 15 minutes.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example(order: impl RedeemsDiscounts, pricing: Pricing) -> laravel::Result<()> {
    /// order.reserve_discounts(&pricing).expires_in(30.minutes()).await?;
    /// # Ok(()) }
    /// ```
    pub fn expires_in(mut self, duration: impl Into<ExactDuration>) -> Self {
        self.expires_in = Some(duration.into());
        self
    }

    async fn reserve(self) -> laravel::Result<Vec<Redemption>> {
        let seconds = seconds(self.expires_in)?;
        let Self {
            source, pricing, ..
        } = self;
        let customer = pricing.customer;
        let organization = pricing.organization_id;
        let mut applied = pricing.applied;
        applied.sort_by_key(|applied| applied.discount_id);

        // Every discount counts a customer's uses, so a limit set later counts the ones before.
        // `insert_or_ignore` would cut a customer past its column on MySQL, so check it first.
        check_customer(customer.as_deref())?;
        if let Some(customer) = &customer {
            for applied in &applied {
                db::table(CUSTOMER_USES)
                    .insert_or_ignore(values! {
                        discount_id: applied.discount_id,
                        customer: customer.as_str(),
                    })
                    .await?;
            }
        }
        db::table(SOURCES)
            .insert_or_ignore(values! {
                source_type: source.kind.as_str(),
                source_id: source.id,
            })
            .await?;

        db::transaction_with_attempts(ATTEMPTS, async move |_| {
            take(&source).await?;
            // The discounts the order has had, as well as the pricing's, so it can let go of
            // those the pricing no longer has.
            let live = source.redemptions();
            let mut discounts = source.history().pluck(Redemption::discount_id).await?;
            discounts.extend(applied.iter().map(|applied| applied.discount_id));
            lock(&discounts).await?;
            let rows = latest(Discount::query().filter(Discount::id.is_in(discounts.clone())))?
                .get()
                .await?;
            for applied in &applied {
                let discount = rows
                    .iter()
                    .find(|discount| discount.id == applied.discount_id)
                    .ok_or_else(|| gone(applied))?;
                check_in(
                    current_organization(),
                    discount.organization_id,
                    discount.id,
                )?;
                check_in(organization, discount.organization_id, discount.id)?;

                let key = format!("{}:{}:{}", discount.id, source.kind, source.id);
                let held =
                    latest(Redemption::query().filter(Redemption::active_key.eq(key.as_str())))?
                        .first()
                        .await?;
                if let Some(held) = held {
                    if held.status == RedemptionStatus::Committed {
                        continue;
                    }
                    // Past its time it expires, as the sweep would. Another code or customer, or
                    // a discount out of its window, gives its use back, then claims its own,
                    // which is refused and leaves it as it was.
                    if !give_back(&held, ReleaseReason::Expired).await? {
                        if held.code_id == applied.code_id
                            && held.customer == customer
                            && latest(open(discount.id)?)?.exists().await?
                        {
                            db::table(REDEMPTIONS)
                                .filter(col("id").eq(held.id))
                                .filter(col("status").eq(RedemptionStatus::Reserved))
                                .update(values! {
                                    amount_amount: applied.amount.amount,
                                    amount_currency: applied.amount.currency.code(),
                                    expires_at: clock::later(seconds)?,
                                    updated_at: clock::now()?,
                                })
                                .await?;
                            continue;
                        }
                        give_back(&held, ReleaseReason::Released).await?;
                    }
                }

                claim(discount, applied, customer.as_deref()).await?;
                db::table(REDEMPTIONS)
                    .insert_get_id(
                        values! {
                            discount_id: discount.id,
                            code_id: applied.code_id,
                            code: applied.code.clone(),
                            customer: customer.clone(),
                            source_type: source.kind.as_str(),
                            source_id: source.id,
                            status: RedemptionStatus::Reserved,
                            amount_amount: applied.amount.amount,
                            amount_currency: applied.amount.currency.code(),
                            active_key: key,
                            expires_at: clock::later(seconds)?,
                            created_at: clock::now()?,
                            updated_at: clock::now()?,
                        },
                        "id",
                    )
                    .await?;
            }

            let reserved = live
                .clone()
                .filter(
                    Redemption::discount_id.is_in(discounts)
                        & Redemption::status.eq(RedemptionStatus::Reserved),
                )
                .order_by("discount_id");
            for redemption in latest(reserved)?.get().await? {
                if !applied
                    .iter()
                    .any(|applied| applied.discount_id == redemption.discount_id)
                {
                    give_back(&redemption, ReleaseReason::Released).await?;
                }
            }
            // An expired one the pricing no longer has is let go too, so it no longer refuses a
            // commit. Its use came back when it expired, so nothing comes back and no event.
            for redemption in lapsed(&source).await? {
                db::table(REDEMPTIONS)
                    .filter(col("id").eq(redemption.id))
                    .filter(col("status").eq(RedemptionStatus::Expired))
                    .update(values! {
                        status: RedemptionStatus::Released,
                        updated_at: clock::now()?,
                    })
                    .await?;
            }
            latest(live.order_by("discount_id"))?.get().await
        })
        .await
    }
}

impl IntoFuture for PendingReservation {
    type Output = laravel::Result<Vec<Redemption>>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.reserve())
    }
}

/// Claim a use of `discount`, in its window, then of `applied`'s code, one of the discount's,
/// then of `customer`'s, each with a conditional update. A refusal names what ran out.
async fn claim(
    discount: &Discount,
    applied: &Applied,
    customer: Option<&str>,
) -> laravel::Result<()> {
    let id = discount.id;
    let code = || {
        applied
            .code
            .clone()
            .unwrap_or_else(|| discount.title.clone())
    };
    // Without its code, a code's discount would skip the code's limit.
    if discount.method == DiscountMethod::Code && applied.code_id.is_none() {
        return Err(gone(applied).into());
    }

    let claimed = open(id)?
        .filter(col("max_uses").is_null() | col("uses").lt(col("max_uses")))
        .update(values! { uses: col("uses") + 1 })
        .await?;
    if claimed == 0 {
        let row = db::table(DISCOUNTS).filter(col("id").eq(id));
        let hidden = row
            .clone()
            .filter(col("disabled").eq(true) | col("starts_at").gt(clock::now()?));
        let ended = row.filter(col("ends_at").le(clock::now()?));
        let error = if latest(hidden)?.exists().await? {
            gone(applied)
        } else if latest(ended)?.exists().await? {
            Error::Expired { code: code() }
        } else {
            Error::UsedUp { code: code() }
        };
        return Err(error.into());
    }

    if let Some(code_id) = applied.code_id {
        let row = db::table(CODES)
            .filter(col("id").eq(code_id))
            .filter(col("discount_id").eq(id));
        let claimed = row
            .clone()
            .filter(col("max_uses").is_null() | col("uses").lt(col("max_uses")))
            .update(values! { uses: col("uses") + 1 })
            .await?;
        if claimed == 0 {
            return Err(if latest(row)?.exists().await? {
                Error::UsedUp { code: code() }
            } else {
                gone(applied)
            }
            .into());
        }
    }

    let Some(customer) = customer else {
        return match discount.max_uses_per_customer {
            Some(_) => Err(Error::CustomerRequired { code: code() }.into()),
            None => Ok(()),
        };
    };
    let mut uses = db::table(CUSTOMER_USES)
        .filter(col("discount_id").eq(id))
        .filter(col("customer").eq(customer));
    if let Some(most) = discount.max_uses_per_customer {
        uses = uses.filter(col("uses").lt(most));
    }
    if uses.update(values! { uses: col("uses") + 1 }).await? == 0 {
        return Err(Error::AlreadyUsed { code: code() }.into());
    }
    Ok(())
}

/// Commit `redemption`, read under its discount's lock, with one conditional update: only before
/// its time is up. Records the event; `false` when the update changed nothing.
async fn commit(redemption: &Redemption) -> laravel::Result<bool> {
    let committed = db::table(REDEMPTIONS)
        .filter(col("id").eq(redemption.id))
        .filter(col("status").eq(RedemptionStatus::Reserved))
        .filter(col("expires_at").gt(clock::now()?))
        .update(values! {
            status: RedemptionStatus::Committed,
            updated_at: clock::now()?,
        })
        .await?;
    if committed == 0 {
        return Ok(false);
    }
    outbox::record(&DiscountRedeemed {
        id: outbox::id(),
        redemption_id: redemption.id,
        discount_id: redemption.discount_id,
        code: redemption.code.clone(),
        customer: redemption.customer.clone(),
        source_type: redemption.source_type.clone(),
        source_id: redemption.source_id,
        amount: redemption.amount,
    })
    .await?;
    Ok(true)
}

/// End `redemption`, read under its discount's lock, for `reason`, with one conditional update:
/// an expiry only once its time is up. Gives the discount's, the code's and the customer's use
/// back and records the event; `false` when the update changed nothing.
async fn give_back(redemption: &Redemption, reason: ReleaseReason) -> laravel::Result<bool> {
    let update = db::table(REDEMPTIONS).filter(col("id").eq(redemption.id));
    let (update, status) = match reason {
        ReleaseReason::Expired => (
            update
                .filter(col("status").eq(RedemptionStatus::Reserved))
                .filter(col("expires_at").le(clock::now()?)),
            RedemptionStatus::Expired,
        ),
        ReleaseReason::Released => (
            update.filter(
                col("status").is_in([RedemptionStatus::Reserved, RedemptionStatus::Committed]),
            ),
            RedemptionStatus::Released,
        ),
    };
    let ended = update
        .update(values! {
            status: status,
            active_key: None::<String>,
            updated_at: clock::now()?,
        })
        .await?;
    if ended == 0 {
        return Ok(false);
    }

    let id = redemption.discount_id;
    give(db::table(DISCOUNTS).filter(col("id").eq(id))).await?;
    if let Some(code) = redemption.code_id {
        give(db::table(CODES).filter(col("id").eq(code))).await?;
    }
    if let Some(customer) = &redemption.customer {
        give(
            db::table(CUSTOMER_USES)
                .filter(col("discount_id").eq(id))
                .filter(col("customer").eq(customer.as_str())),
        )
        .await?;
    }
    outbox::record(&DiscountReleased {
        id: outbox::id(),
        redemption_id: redemption.id,
        discount_id: id,
        code: redemption.code.clone(),
        customer: redemption.customer.clone(),
        source_type: redemption.source_type.clone(),
        source_id: redemption.source_id,
        amount: redemption.amount,
        reason,
        redeemed: redemption.status == RedemptionStatus::Committed,
    })
    .await?;
    Ok(true)
}

/// The row of discount `id` while it's switched on and in its window, by the database's clock.
fn open(id: i64) -> laravel::Result<Builder> {
    Ok(db::table(DISCOUNTS)
        .filter(col("id").eq(id))
        .filter(col("disabled").eq(false))
        .filter(col("starts_at").is_null() | col("starts_at").le(clock::now()?))
        .filter(col("ends_at").is_null() | col("ends_at").gt(clock::now()?)))
}

/// Why `applied` can't be reserved when its discount is gone, disabled, or hasn't started: as far
/// as a customer can tell, a code doesn't exist, and an automatic discount has ended.
fn gone(applied: &Applied) -> Error {
    match &applied.code {
        Some(code) => Error::CodeNotFound { code: code.clone() },
        None => Error::Expired {
            code: applied.title.clone(),
        },
    }
}

/// Give a use back to the row `row` names, never below 0.
async fn give(row: Builder) -> laravel::Result<()> {
    row.filter(col("uses").gt(0))
        .update(values! { uses: col("uses") - 1 })
        .await?;
    Ok(())
}

/// Take `source`'s row with an update that changes nothing, so its reserves, commits and releases
/// run one at a time; it's taken before its discounts'. One that has never reserved has no row,
/// and nothing to commit or release. On SQLite it makes the transaction's first statement a
/// write.
///
/// What the source holds is then read without a lock: only these change it, and a shared lock
/// taken before the discounts' would be a gap lock on MySQL, deadlocking with another order's
/// insert.
async fn take(source: &Source) -> laravel::Result<()> {
    db::table(SOURCES)
        .filter(col("source_type").eq(source.kind.as_str()))
        .filter(col("source_id").eq(source.id))
        .update(values! { source_id: col("source_id") })
        .await?;
    Ok(())
}

/// Take `discounts`' rows, in id order, with an update that changes nothing, so every change to a
/// discount, its codes, its customers' uses and its redemptions waits for the one before.
async fn lock(discounts: &[i64]) -> laravel::Result<()> {
    let mut discounts = discounts.to_vec();
    discounts.sort_unstable();
    discounts.dedup();
    for discount in discounts {
        db::table(DISCOUNTS)
            .filter(col("id").eq(discount))
            .update(values! { uses: col("uses") })
            .await?;
    }
    Ok(())
}

/// The query, reading what's committed: MySQL's plain read would see the transaction's snapshot,
/// which an application's transaction around this one may have taken before the lock.
fn latest<M>(query: Builder<M>) -> laravel::Result<Builder<M>> {
    Ok(match db::default_connection()?.driver() {
        Driver::MySql | Driver::MariaDb => query.shared_lock(),
        Driver::Postgres | Driver::Sqlite => query,
    })
}

/// `source`'s reservations the sweep expired that it hasn't reserved again or let go of since:
/// each discount's newest redemption, when that one is `Expired`. In discount id order; read
/// under the discounts' lock.
async fn lapsed(source: &Source) -> laravel::Result<Vec<Redemption>> {
    let mut newest = latest(
        source
            .history()
            .oldest(Redemption::discount_id)
            .latest(Redemption::id),
    )?
    .get()
    .await?;
    newest.dedup_by_key(|redemption| redemption.discount_id);
    newest.retain(|redemption| redemption.status == RedemptionStatus::Expired);
    Ok(newest)
}

/// What an error calls `redemption`: its code, or its discount's title.
async fn name(redemption: &Redemption) -> laravel::Result<String> {
    if let Some(code) = &redemption.code {
        return Ok(code.clone());
    }
    Ok(Discount::query()
        .filter(Discount::id.eq(redemption.discount_id))
        .first()
        .await?
        .map(|discount| discount.title)
        .unwrap_or_default())
}

/// The seconds a reservation lasts: `expires_in`, or the configured default.
fn seconds(expires_in: Option<ExactDuration>) -> laravel::Result<i64> {
    let duration = expires_in.unwrap_or_else(|| DiscountConfig::current().reserve_for);
    let seconds = i64::try_from(duration.as_secs()).unwrap_or(i64::MAX);
    if seconds < 1 {
        return Err(Error::invalid(
            "A discount must be kept for a second or more.",
            format!(
                "a reservation that lasts {duration} runs out at once: give it a second or more, such as .expires_in(15.minutes())"
            ),
        )
        .into());
    }
    if seconds > LONGEST_RESERVATION {
        return Err(Error::invalid(
            "A discount can be kept for 30 days at most.",
            format!(
                "a reservation that lasts {duration} is over 30 days, the longest one keeps a use: give it 30 days or less, such as .expires_in(15.minutes())"
            ),
        )
        .into());
    }
    Ok(seconds)
}
