use laravel::model::{Draft, Hooks, model};
use laravel::time::Timestamp;

use crate::Discount;
use crate::integrations::organization::current_organization;

/// One code of a discount: a row of `discount_codes`. It's kept trimmed and in upper case, and
/// matched without case, so `summer10` finds `SUMMER10`; it's unique in the organization.
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example(discount: Discount) -> laravel::Result<()> {
/// for code in discount.codes().get().await? {
///     println!("{} is used {} times", code.code, code.uses);
/// }
/// # Ok(()) }
/// ```
#[model(table = "discount_codes", hooks)]
#[non_exhaustive]
pub struct DiscountCode {
    pub id: i64,
    pub discount_id: i64,
    /// Its discount's organization.
    #[default]
    pub organization_id: i64,
    pub code: String,
    /// This code's uses in all: a bulk code's is 1. `None` is no limit but its discount's.
    pub max_uses: Option<i64>,
    /// Its redemptions that are `Reserved` or `Committed`.
    #[default]
    pub uses: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A new code is trimmed and in upper case, and belongs to the current organization unless the
/// create names one.
impl Hooks for DiscountCode {
    async fn creating(draft: &mut Draft<Self>) -> laravel::Result<()> {
        if let Some(code) = draft.get(Self::code) {
            let code = normalize(code);
            draft.set(Self::code, code);
        }
        if draft.get(Self::organization_id).is_none() {
            draft.set(Self::organization_id, current_organization());
        }
        Ok(())
    }
}

/// A code as it's kept and looked up: trimmed, in upper case.
pub(crate) fn normalize(code: &str) -> String {
    code.trim().to_uppercase()
}

impl DiscountCode {
    /// The code `code` of organization `organization_id`, without case, with its discount.
    pub(crate) async fn find_in(
        organization_id: i64,
        code: &str,
    ) -> laravel::Result<Option<(Self, Discount)>> {
        let Some(found) = Self::query()
            .filter(Self::organization_id.eq(organization_id) & Self::code.eq(normalize(code)))
            .first()
            .await?
        else {
            return Ok(None);
        };
        Ok(Discount::find(found.discount_id)
            .await?
            .map(|discount| (found, discount)))
    }
}

impl Discount {
    /// The current organization's discount with the code `code`, matched without case, or
    /// `None`.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let summer = Discount::find_by_code("summer10").await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// The database's, when it can't be read.
    pub async fn find_by_code(code: &str) -> laravel::Result<Option<Self>> {
        Ok(DiscountCode::find_in(current_organization(), code)
            .await?
            .map(|(_, discount)| discount))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_trimmed_and_upper_case() {
        assert_eq!(normalize("  summer10 "), "SUMMER10");
        assert_eq!(normalize("inf-ab23"), "INF-AB23");
    }
}
