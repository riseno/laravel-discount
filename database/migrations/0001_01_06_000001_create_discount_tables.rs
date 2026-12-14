use laravel::db::{self, Transaction};
use laravel_currency::MoneyBlueprint;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // `organization_id` is 0 without the `organization` feature, so turning the feature on later
    // needs no migration. `uses` changes only by conditional updates, `uses < max_uses`, and the
    // checks back them up.
    tx.schema()
        .create("discounts", |table| {
            table.id();
            table.big_integer("organization_id").default(0);
            table.string("title");
            table.string("method").length(16);
            table.string("kind").length(16);
            table.string("class").length(16);
            table.big_integer("amount_off_amount").nullable();
            table.string("amount_off_currency").length(8).nullable();
            table.string("percent_off").length(16).nullable();
            table.big_integer("buy_quantity").nullable();
            table.big_integer("get_quantity").nullable();
            table.big_integer("min_subtotal_amount").nullable();
            table.string("min_subtotal_currency").length(8).nullable();
            table.big_integer("min_quantity").nullable();
            table.timestamp("starts_at").nullable();
            table.timestamp("ends_at").nullable();
            table.boolean("disabled").default(false);
            table.big_integer("max_uses").nullable();
            table.big_integer("uses").default(0);
            table.big_integer("max_uses_per_customer").nullable();
            table.boolean("combines_with_product").default(false);
            table.boolean("combines_with_order").default(false);
            table.boolean("combines_with_shipping").default(false);
            table.timestamps();
            table.index(["organization_id", "method"]);
            table.check("discounts_uses", db::raw!("uses >= 0"));
        })
        .await?;

    // `code` is stored upper case, so the unique index makes codes unique without case.
    tx.schema()
        .create("discount_codes", |table| {
            table.id();
            table.foreign_id("discount_id").references("discounts").cascade_on_delete();
            table.big_integer("organization_id").default(0);
            table.string("code").length(64);
            table.big_integer("max_uses").nullable();
            table.big_integer("uses").default(0);
            table.timestamps();
            table.unique(["organization_id", "code"]);
            table.check("discount_codes_uses", db::raw!("uses >= 0"));
        })
        .await?;

    tx.schema()
        .create("discount_items", |table| {
            table.id();
            table.foreign_id("discount_id").references("discounts").cascade_on_delete();
            table.string("role").length(16);
            table.string("match_by").length(8);
            table.string("value");
            table.unique(["discount_id", "role", "match_by", "value"]);
        })
        .await?;

    // `active_key` is `{discount_id}:{source_type}:{source_id}` while the redemption is reserved
    // or committed and NULL after, so an order holds one use of a discount, and a retry never
    // counts twice.
    tx.schema()
        .create("discount_redemptions", |table| {
            table.id();
            table.foreign_id("discount_id").references("discounts").cascade_on_delete();
            table.big_integer("code_id").nullable();
            table.string("code").length(64).nullable();
            table.string("customer").nullable();
            table.string("source_type");
            table.big_integer("source_id");
            table.string("status").length(16);
            table.money("amount");
            table.string("active_key").nullable().unique();
            table.timestamp("expires_at");
            table.timestamps();
            table.index(["status", "expires_at"]);
            table.index(["source_type", "source_id", "status"]);
        })
        .await?;

    // A customer's uses of a discount, for `max_uses_per_customer`, claimed the way `uses` is.
    tx.schema()
        .create("discount_customer_uses", |table| {
            table.foreign_id("discount_id").references("discounts").cascade_on_delete();
            table.string("customer");
            table.big_integer("uses").default(0);
            table.primary(["discount_id", "customer"]);
            table.check("discount_customer_uses_uses", db::raw!("uses >= 0"));
        })
        .await?;

    // An order that has reserved: its row is taken first, so one order's reserves, commits and
    // releases run one at a time, and each reads what the order holds under it.
    tx.schema()
        .create("discount_sources", |table| {
            table.string("source_type");
            table.big_integer("source_id");
            table.primary(["source_type", "source_id"]);
        })
        .await?;

    tx.schema()
        .create("discount_outbox", |table| {
            table.id();
            table.string("event_id").length(26).unique();
            table.string("name").length(64);
            table.long_text("payload");
            table.big_integer("attempts").default(0);
            table.timestamp("locked_until").nullable();
            table.timestamp("published_at").nullable();
            table.text("last_error").nullable();
            table.timestamp("created_at").nullable();
            table.index(["published_at", "id"]);
        })
        .await?;

    tx.schema()
        .create("discount_inbox", |table| {
            table.string("consumer").length(128);
            table.string("event_id").length(26);
            table.timestamp("created_at").nullable();
            table.primary(["consumer", "event_id"]);
        })
        .await
}
