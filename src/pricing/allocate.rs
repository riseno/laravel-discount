use laravel_currency::Money;

use crate::Error;

/// `amount` split across lines in proportion to what each still costs, `costs`, in whole minor
/// units: each share rounds down and the units left over go to the largest remainders, the
/// earlier on a tie (laravel-currency's `Money::allocate`), so the shares add up to it exactly.
/// It's capped at what the lines cost in all, so no line goes below zero, and a line that costs
/// nothing gets nothing.
#[allow(dead_code, reason = "step 3 allocates with it")]
pub(crate) fn split(amount: Money, costs: &[Money]) -> Result<Vec<Money>, Error> {
    let zero = Money::zero(amount.currency)?;
    let total = costs
        .iter()
        .try_fold(zero, |total, &cost| total.add(cost))?;
    if total.is_zero() || amount.amount <= 0 {
        return Ok(vec![zero; costs.len()]);
    }
    // A line never costs below zero: the basket refuses a negative unit, and each discount is
    // capped here.
    let ratios: Vec<u64> = costs
        .iter()
        .map(|cost| cost.amount.cast_unsigned())
        .collect();
    Ok(Money::min([amount, total])?.allocate(&ratios)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd(amounts: &[&str]) -> Vec<Money> {
        amounts
            .iter()
            .map(|amount| Money::of(*amount, "USD").unwrap())
            .collect()
    }

    #[test]
    fn shares_add_up_to_the_cent_and_follow_the_costs() {
        let shares = split(usd(&["10.00"])[0], &usd(&["10.00", "10.00", "10.00"])).unwrap();
        assert_eq!(
            shares,
            usd(&["3.34", "3.33", "3.33"]),
            "the spare cent goes to the first"
        );

        let shares = split(usd(&["5.00"])[0], &usd(&["38.00", "12.00", "0.00"])).unwrap();
        assert_eq!(shares, usd(&["3.80", "1.20", "0.00"]));

        let costs = usd(&["0.07", "19.99", "3.33", "1000.01"]);
        for cents in [1, 7, 99, 1_000, 12_345, 102_340] {
            let amount = Money::of_minor(cents, "USD").unwrap();
            let shares = split(amount, &costs).unwrap();
            assert_eq!(Money::sum(&shares).unwrap(), amount);
            assert!(
                shares
                    .iter()
                    .zip(&costs)
                    .all(|(share, cost)| share.amount <= cost.amount)
            );
        }
    }

    #[test]
    fn a_discount_is_capped_at_what_the_lines_cost() {
        let shares = split(usd(&["50.00"])[0], &usd(&["19.00", "0.00", "6.00"])).unwrap();
        assert_eq!(shares, usd(&["19.00", "0.00", "6.00"]));

        let free = usd(&["0.00", "0.00"]);
        assert_eq!(split(usd(&["5.00"])[0], &free).unwrap(), free);
        assert_eq!(split(usd(&["5.00"])[0], &[]).unwrap(), []);
    }

    #[test]
    fn money_in_another_currency_is_refused() {
        let euros = Money::of("5.00", "EUR").unwrap();
        assert!(matches!(
            split(euros, &usd(&["10.00"])),
            Err(Error::Money(_))
        ));
    }
}
