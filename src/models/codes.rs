use laravel::db::{self, Values, values};
use laravel::time::Timestamp;

use crate::models::builder::is_code;
use crate::models::code::normalize;
use crate::{Discount, Error, PendingDiscount};

/// The characters of a made code: no `0`, `1`, `I`, `L` or `O`, which read as others.
const ALPHABET: &str = "23456789ABCDEFGHJKMNPQRSTUVWXYZ";

/// A made code's characters after its prefix, unless `.length(..)` says: 10 of 31 are about 50
/// bits, which a throttled guesser doesn't find among 10,000 codes.
const LENGTH: usize = 10;

/// The most codes one insert writes.
const BATCH: u64 = 500;

/// Times the codes that collided are made again before it gives up.
const ROUNDS: u32 = 5;

impl Discount {
    /// A discount with `count` codes, made at random, each for one use: 1 to 10,000 codes,
    /// titled `title`. `.prefix(..)` starts them, and `.length(..)` says how many characters
    /// follow it.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let influencers = Discount::bulk("Influencers", 500)
    ///     .prefix("INF-")
    ///     .percent(15)
    ///     .create()
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn bulk(title: impl Into<String>, count: u32) -> PendingDiscount {
        let mut pending = PendingDiscount::new(Some(title.into()), None);
        pending.count = Some(count);
        pending
    }
}

impl PendingDiscount {
    /// What a bulk discount's codes start with, kept in upper case: there's none unless this
    /// says.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::bulk("Influencers", 500).prefix("INF-").percent(15);
    /// ```
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    /// How many characters a bulk discount's codes have after the prefix: 8 to 32, and 10
    /// unless this says. Fewer would let a guesser find one.
    ///
    /// ```no_run
    /// # use laravel_discount::prelude::*;
    /// let pending = Discount::bulk("Influencers", 500).length(12).percent(15);
    /// ```
    pub fn length(mut self, length: usize) -> Self {
        self.length = Some(length);
        self
    }

    /// [`Error::Invalid`] for a count, prefix or length the codes can't have.
    pub(super) fn check_bulk(&self) -> Result<(), Error> {
        let call = self.call();
        let Some(count) = self.count else {
            if self.prefix.is_some() || self.length.is_some() {
                return Err(Error::invalid(
                    "Only a bulk discount's codes have a prefix and a length.",
                    format!(
                        "{call} has .prefix(..) or .length(..): give them to Discount::bulk(title, count)"
                    ),
                ));
            }
            return Ok(());
        };
        if !(1..=10_000).contains(&count) {
            return Err(Error::invalid(
                "A bulk discount has 1 to 10,000 codes.",
                format!("{call} is out of range: give 1 to 10,000 codes"),
            ));
        }
        let length = self.length.unwrap_or(LENGTH);
        if !(8..=32).contains(&length) {
            return Err(Error::invalid(
                "A bulk discount's codes have 8 to 32 characters after the prefix.",
                format!(".length({length}) is out of range: give 8 to 32"),
            ));
        }
        let prefix = normalize(self.prefix.as_deref().unwrap_or_default());
        if !is_code(&prefix) || prefix.len() + length > 64 {
            return Err(Error::invalid(
                "A code must be 1 to 64 letters, digits, dashes or underscores.",
                format!(
                    ".prefix({prefix:?}) with .length({length}) isn't up to 64 of A-Z, 0-9, - and _: give a shorter prefix or length"
                ),
            ));
        }
        Ok(())
    }

    /// Writes a bulk discount's codes for `discount`, in its transaction, each `make` of the
    /// prefix and length: the ones that collide with a code already taken are made again, for a
    /// few rounds.
    pub(super) async fn insert_bulk_codes(
        &self,
        discount: &Discount,
        mut make: impl FnMut(&str, usize) -> String,
    ) -> laravel::Result<()> {
        let Some(count) = self.count else {
            return Ok(());
        };
        let prefix = normalize(self.prefix.as_deref().unwrap_or_default());
        let length = self.length.unwrap_or(LENGTH);
        let now = Timestamp::now();
        let mut missing = u64::from(count);
        for _ in 0..ROUNDS {
            let mut left = missing;
            while left > 0 {
                let batch = left.min(BATCH);
                left -= batch;
                let codes: Vec<String> = (0..batch).map(|_| make(&prefix, length)).collect();
                // `insert_or_ignore` would cut a code past its column on MySQL, and skip a
                // blank one on SQLite, so check them first.
                if let Some(code) = codes
                    .iter()
                    .find(|code| code.is_empty() || code.len() > 64 || !is_code(code))
                {
                    return Err(Error::invalid(
                        "A code must be 1 to 64 letters, digits, dashes or underscores.",
                        format!("A made code, {code:?}, isn't 1 to 64 of A-Z, 0-9, - and _"),
                    )
                    .into());
                }
                let rows: Vec<Values> = codes
                    .into_iter()
                    .map(|code| {
                        values! {
                            discount_id: discount.id,
                            organization_id: discount.organization_id,
                            code: code,
                            max_uses: 1,
                            created_at: now,
                            updated_at: now,
                        }
                    })
                    .collect();
                missing -= db::table("discount_codes").insert_or_ignore(rows).await?;
            }
            if missing == 0 {
                return Ok(());
            }
        }
        Err(Error::CodeTaken { code: prefix }.into())
    }
}

/// `prefix` and `length` characters of [`ALPHABET`], at random.
pub(super) fn generate(prefix: &str, length: usize) -> String {
    let mut code = prefix.to_owned();
    while code.len() < prefix.len() + length {
        let random = laravel::str::random(length);
        let kept = random
            .chars()
            .filter(|character| ALPHABET.contains(*character));
        code.extend(kept.take(prefix.len() + length - code.len()));
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{cluster, error};

    #[test]
    fn made_codes_are_the_prefix_and_the_alphabet() {
        let code = generate("INF-", 12);
        assert_eq!(code.len(), 16);
        assert!(code.starts_with("INF-"));
        assert!(
            code[4..]
                .chars()
                .all(|character| ALPHABET.contains(character))
        );
        assert_ne!(generate("", 32), generate("", 32));
    }

    #[tokio::test]
    async fn a_made_code_that_would_be_cut_or_skipped_is_refused() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                let discount = Discount::code("INF-OWNER")
                    .percent(10)
                    .create()
                    .await
                    .unwrap();
                for made in ["x".repeat(65), String::new(), "lower".into()] {
                    let failed = Discount::bulk("Influencers", 2)
                        .percent(10)
                        .insert_bulk_codes(&discount, |_, _| made.clone())
                        .await
                        .unwrap_err();
                    assert!(matches!(error(&failed), Error::Invalid { .. }), "{made:?}");
                }
                let written = db::table("discount_codes").count().await.unwrap();
                assert_eq!(written, 1, "only the discount's own code");
            })
            .await;
    }

    #[tokio::test]
    async fn codes_that_collide_every_round_give_up_as_taken() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                let taken = Discount::code("INF-TAKEN")
                    .percent(10)
                    .create()
                    .await
                    .unwrap();
                let mut made = 0;
                let failed = Discount::bulk("Influencers", 3)
                    .prefix("inf-")
                    .percent(10)
                    .insert_bulk_codes(&taken, |prefix, _| {
                        made += 1;
                        format!("{prefix}TAKEN")
                    })
                    .await
                    .unwrap_err();
                assert_eq!(
                    error(&failed),
                    Error::CodeTaken {
                        code: "INF-".into()
                    }
                );
                assert_eq!(made, 3 * ROUNDS, "each round makes the 3 again");
            })
            .await;
    }
}
