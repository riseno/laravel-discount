//! Whether a discount holds for a basket (its items, currency and minimums), what it takes off
//! each line (an amount, a percent, free shipping, or buy X get Y), and which discounts are
//! chosen and combine. The window and the limits need the database, so `Discount::price` checks
//! them before these.

use std::cmp::Reverse;

use laravel_currency::Money;

use crate::pricing::split;
use crate::{
    Applied, Basket, Discount, DiscountCode, DiscountItem, DiscountKind, Error, ItemRole, Line,
    Pricing, Rejected,
};

/// A discount that may apply to a basket: an automatic one, or the one a code of the basket
/// names, with the code as the basket has it and its row.
#[derive(Clone)]
pub(crate) struct Candidate {
    pub(crate) discount: Discount,
    pub(crate) code: Option<(String, DiscountCode)>,
    pub(crate) items: Vec<DiscountItem>,
}

impl Candidate {
    /// What its refusals name: its code as stored, or an automatic discount's title.
    pub(crate) fn name(&self) -> &str {
        self.code
            .as_ref()
            .map_or(&self.discount.title, |(_, row)| &row.code)
    }

    /// List it in `pricing`'s rejected with the error `refusal` makes of its name, when it's a
    /// code; an automatic one is left out silently.
    pub(crate) fn reject(&self, pricing: &mut Pricing, refusal: impl FnOnce(String) -> Error) {
        if let Some((entered, _)) = &self.code {
            pricing.rejected.push(Rejected {
                code: entered.clone(),
                error: refusal(self.name().to_owned()),
            });
        }
    }

    /// Whether it takes nothing off with `shares`. Free shipping takes nothing off the lines, and
    /// counts.
    fn saves_nothing(&self, shares: &[Money]) -> bool {
        self.discount.kind != DiscountKind::FreeShipping
            && shares.iter().all(|share| share.is_zero())
    }

    /// Whether it applies to `line`: one of its items of `role` matches it, or it has none.
    fn on(&self, role: ItemRole, line: &Line) -> bool {
        let mut items = self.items.iter().filter(|row| row.role == role).peekable();
        items.peek().is_none() || items.any(|row| row.item.matches(line))
    }

    /// Whether `basket` meets its conditions, over the lines it applies to (for buy X get Y, the
    /// bought ones) at full price.
    pub(crate) fn holds(&self, basket: &Basket) -> Result<(), Error> {
        let discount = &self.discount;
        let code = || self.name().to_owned();
        let role = if discount.kind == DiscountKind::BuyXGetY {
            ItemRole::Bought
        } else {
            ItemRole::Discounted
        };
        let lines: Vec<&Line> = basket
            .lines
            .iter()
            .filter(|line| self.on(role, line))
            .collect();
        if lines.is_empty() {
            return Err(Error::NoQualifyingItems { code: code() });
        }
        for money in [discount.min_subtotal.money(), discount.amount_off.money()]
            .into_iter()
            .flatten()
        {
            if money.currency != basket.currency {
                return Err(Error::WrongCurrency {
                    code: code(),
                    currency: money.currency,
                });
            }
        }
        if let Some(minimum) = discount.min_subtotal.money() {
            let subtotal = lines
                .iter()
                .try_fold(Money::zero(basket.currency)?, |sum, line| {
                    sum.add(line.unit.times(line.quantity)?)
                })?;
            if subtotal.less_than(minimum)? {
                return Err(Error::MinimumSubtotal {
                    code: code(),
                    minimum,
                });
            }
        }
        if let Some(minimum) = discount.min_quantity
            && lines.iter().map(|line| line.quantity).sum::<i64>() < minimum
        {
            return Err(Error::MinimumQuantity {
                code: code(),
                minimum,
            });
        }
        Ok(())
    }

    /// What it takes off each of `pricing`'s lines, of what each still costs.
    fn shares(&self, basket: &Basket, pricing: &Pricing) -> Result<Vec<Money>, Error> {
        let discount = &self.discount;
        let zero = Money::zero(basket.currency)?;
        let costs: Vec<Money> = basket
            .lines
            .iter()
            .zip(&pricing.lines)
            .map(|(line, priced)| {
                if self.on(ItemRole::Discounted, line) {
                    priced.total
                } else {
                    zero
                }
            })
            .collect();
        match discount.kind {
            DiscountKind::AmountOff => split(discount.amount_off.money().unwrap_or(zero), &costs),
            DiscountKind::PercentOff => {
                let total = costs.iter().try_fold(zero, |sum, &cost| sum.add(cost))?;
                split(discount.percent_off.of_money(total)?, &costs)
            }
            DiscountKind::FreeShipping => Ok(vec![zero; costs.len()]),
            DiscountKind::BuyXGetY => self.buy_x_get_y(basket, pricing),
        }
    }

    /// Buy X get Y's shares: each unit given away takes its price off its line, or its
    /// `percent_off` when it has one. A unit's price is what its line still costs, per unit,
    /// rounded down.
    fn buy_x_get_y(&self, basket: &Basket, pricing: &Pricing) -> Result<Vec<Money>, Error> {
        let discount = &self.discount;
        let (Some(buy @ 1..), Some(get @ 1..)) = (discount.buy_quantity, discount.get_quantity)
        else {
            return Ok(vec![Money::zero(basket.currency)?; basket.lines.len()]);
        };
        let units: Vec<Units> = basket
            .lines
            .iter()
            .zip(&pricing.lines)
            .map(|(line, priced)| Units {
                price: priced.total.amount / line.quantity,
                quantity: line.quantity,
                bought: self.on(ItemRole::Bought, line),
                given: self.on(ItemRole::Discounted, line),
            })
            .collect();
        given_away(buy, get, &units)
            .into_iter()
            .zip(&units)
            .map(|(free, line)| {
                let off = Money::of_minor(line.price * free, basket.currency)?;
                Ok(if discount.percent_off.is_some() {
                    discount.percent_off.of_money(off)?
                } else {
                    off
                })
            })
            .collect()
    }

    /// Whether it and `other` stack: two discounts, not two codes of one, each combining with
    /// the other's class.
    fn stacks_with(&self, other: &Self) -> bool {
        self.discount.id != other.discount.id
            && self.discount.combines_with(other.discount.class)
            && other.discount.combines_with(self.discount.class)
    }
}

/// Choose among `candidates`, which hold for `basket`, and take them off `pricing`, which is at
/// full price. Each one's saving is what it takes off alone, and one that saves nothing but free
/// shipping isn't chosen, so it keeps no other out. They're taken largest saving first (a tie goes
/// to the automatic one, then the lower id), and each joins only if it stacks with every one taken
/// before it. The chosen apply `Product`, then `Order`, then `Shipping`, each class in the order
/// chosen, each of what the earlier left; one the earlier left nothing to take is dropped. A code
/// left out is rejected with `DoesntCombine`, naming the one in its way, or `NothingOff`; an
/// automatic one is left out silently.
pub(crate) fn choose(
    basket: &Basket,
    pricing: &mut Pricing,
    candidates: Vec<Candidate>,
) -> Result<(), Error> {
    let zero = Money::zero(basket.currency)?;
    let mut savings = Vec::new();
    for candidate in candidates {
        let shares = candidate.shares(basket, pricing)?;
        if candidate.saves_nothing(&shares) {
            candidate.reject(pricing, |code| Error::NothingOff { code });
            continue;
        }
        let saving = shares.iter().try_fold(zero, |sum, &share| sum.add(share))?;
        savings.push((saving.amount, candidate));
    }
    savings.sort_by_key(|(saving, candidate)| {
        (
            Reverse(*saving),
            candidate.code.is_some(),
            candidate.discount.id,
        )
    });
    let mut chosen: Vec<Candidate> = Vec::new();
    for (_, candidate) in savings {
        let Some(taken) = chosen.iter().find(|taken| !candidate.stacks_with(taken)) else {
            chosen.push(candidate);
            continue;
        };
        let with = taken.name().to_owned();
        candidate.reject(pricing, |code| Error::DoesntCombine { code, with });
    }
    chosen.sort_by_key(|candidate| candidate.discount.class as u8);
    for candidate in chosen {
        let shares = candidate.shares(basket, pricing)?;
        if candidate.saves_nothing(&shares) {
            candidate.reject(pricing, |code| Error::NothingOff { code });
            continue;
        }
        let discount = &candidate.discount;
        let applied = Applied {
            discount_id: discount.id,
            code: candidate.code.as_ref().map(|(_, row)| row.code.clone()),
            code_id: candidate.code.as_ref().map(|(_, row)| row.id),
            title: discount.title.clone(),
            kind: discount.kind,
            class: discount.class,
            amount: zero,
        };
        pricing.take(applied, &shares)?;
    }
    Ok(())
}

/// A line, as buy X get Y counts it.
struct Units {
    /// A unit's price, in minor units.
    price: i64,
    quantity: i64,
    /// Whether it's of the items bought, and of those given.
    bought: bool,
    given: bool,
}

/// How many units of each line buy `buy` get `get` gives away. Each set takes the dearest `buy`
/// units of the lines bought, then the cheapest `get` units left of the lines given, so a unit
/// counts once and the cheapest are the ones given away; it repeats while there are enough.
fn given_away(buy: i64, get: i64, lines: &[Units]) -> Vec<i64> {
    let mut left: Vec<i64> = lines.iter().map(|line| line.quantity).collect();
    let mut free = vec![0; lines.len()];
    let mut dearest: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].bought).collect();
    dearest.sort_by_key(|&i| (Reverse(lines[i].price), i));
    let mut cheapest: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].given).collect();
    cheapest.sort_by_key(|&i| (lines[i].price, i));
    let first = |order: &[usize], left: &[i64]| order.iter().copied().find(|&i| left[i] > 0);
    while let (Some(bought), Some(given)) = (first(&dearest, &left), first(&cheapest, &left)) {
        // As many sets as one line bought and one given have, at once: a line can have a
        // billion units.
        let sets = if bought == given {
            left[bought] / buy.saturating_add(get)
        } else {
            (left[bought] / buy).min(left[given] / get)
        };
        if sets > 0 {
            left[bought] -= sets * buy;
            left[given] -= sets * get;
            free[given] += sets * get;
            continue;
        }
        // A set across lines; each one empties a line, so there are few.
        if take(&dearest, &mut left, buy).is_none() {
            break;
        }
        let Some(taken) = take(&cheapest, &mut left, get) else {
            break;
        };
        for (i, units) in taken {
            free[i] += units;
        }
    }
    free
}

/// `count` units off the lines `order` names, first to last, and how many of each: `None` when
/// they have fewer.
fn take(order: &[usize], left: &mut [i64], mut count: i64) -> Option<Vec<(usize, i64)>> {
    let mut taken = Vec::new();
    for &i in order {
        let units = count.min(left[i]);
        if units > 0 {
            left[i] -= units;
            count -= units;
            taken.push((i, units));
        }
    }
    (count == 0).then_some(taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(price: i64, quantity: i64, bought: bool, given: bool) -> Units {
        Units {
            price,
            quantity,
            bought,
            given,
        }
    }

    #[test]
    fn buy_x_get_y_gives_the_cheapest_units_away_once_each() {
        // Buy 1 get 1 on the same items: the dearest is bought, the cheapest given away.
        let same = [units(1000, 1, true, true), units(400, 2, true, true)];
        assert_eq!(given_away(1, 1, &same), [0, 1], "a third unit is left");

        // Buy 2 shirts get 1 sock: a set spans the shirts' lines.
        let mixed = [
            units(2500, 1, true, false),
            units(1900, 2, true, false),
            units(300, 1, false, true),
            units(500, 1, false, true),
        ];
        assert_eq!(given_away(2, 1, &mixed), [0, 0, 1, 0], "one set of 2");

        // A billion units are counted in sets, not one by one.
        let many = [units(100, 1_000_000_000, true, true)];
        assert_eq!(given_away(1, 1, &many), [500_000_000]);
        let split = [
            units(100, 999_999_999, true, false),
            units(50, 7, false, true),
        ];
        assert_eq!(given_away(3, 2, &split), [0, 6]);
    }
}
