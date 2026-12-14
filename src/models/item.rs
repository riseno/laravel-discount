use laravel::db;
use laravel::model::model;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::Line;

/// What an [`Item`] matches a line by: its id or one of its tags, the app's strings.
///
/// ```
/// use laravel_discount::ItemMatch;
///
/// assert_eq!(serde_json::to_value(ItemMatch::Tag).unwrap(), "tag");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ItemMatch {
    /// The line's id, such as a SKU.
    Id,
    /// One of the line's tags, such as a collection's handle.
    Tag,
}

/// Which lines a discount applies to, or needs bought: [`Item::id`] or [`Item::tag`]. The ids
/// and tags are the app's, matched exactly; this package doesn't know what a product is.
///
/// ```
/// use laravel_discount::prelude::*;
///
/// let line = Line::new("TSHIRT-S-RED", 1, Money::of("19.00", "USD")?).tags(["shirt", "summer"]);
/// assert!(Item::tag("summer").matches(&line));
/// assert!(Item::id("TSHIRT-S-RED").matches(&line));
/// assert!(!Item::id("tshirt-s-red").matches(&line));
/// # Ok::<_, laravel_currency::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, db::Embed)]
#[non_exhaustive]
pub struct Item {
    pub match_by: ItemMatch,
    pub value: String,
}

impl Item {
    /// The line whose id is `id`.
    ///
    /// ```
    /// let item = laravel_discount::Item::id("TSHIRT-S-RED");
    /// ```
    #[must_use]
    pub fn id(id: impl Into<String>) -> Self {
        Self {
            match_by: ItemMatch::Id,
            value: id.into(),
        }
    }

    /// The lines tagged `tag`.
    ///
    /// ```
    /// let item = laravel_discount::Item::tag("summer");
    /// ```
    #[must_use]
    pub fn tag(tag: impl Into<String>) -> Self {
        Self {
            match_by: ItemMatch::Tag,
            value: tag.into(),
        }
    }

    /// Whether `line` is this item.
    #[must_use]
    pub fn matches(&self, line: &Line) -> bool {
        match self.match_by {
            ItemMatch::Id => line.id == self.value,
            ItemMatch::Tag => line.tags.contains(&self.value),
        }
    }
}

/// What a discount's item is for: the lines it takes money off, or, for buy X get Y, the lines
/// that must be bought.
///
/// ```
/// use laravel_discount::ItemRole;
///
/// assert_eq!(serde_json::to_value(ItemRole::Bought).unwrap(), "bought");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ItemRole {
    /// The lines it takes money off: `.on(..)`, or the Y of buy X get Y.
    Discounted,
    /// The lines that must be bought: the X of buy X get Y.
    Bought,
}

/// One item of a discount: a row of `discount_items`. A discount with no `Discounted` item
/// applies to every line.
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example(discount: Discount) -> laravel::Result<()> {
/// for row in discount.items().get().await? {
///     println!("{:?} {:?} {}", row.role, row.item.match_by, row.item.value);
/// }
/// # Ok(()) }
/// ```
#[model(table = "discount_items")]
#[non_exhaustive]
pub struct DiscountItem {
    pub id: i64,
    pub discount_id: i64,
    pub role: ItemRole,
    /// In the columns `match_by` and `value`.
    #[embed(prefix = "")]
    pub item: Item,
}
