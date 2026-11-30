use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    sku: String,
    name: String,
    price_cents: i64,
    #[serde(default)]
    stock_qty: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateProduct {
    sku: String,
    name: String,
    price_cents: i64,
    is_active: bool,
    version: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StockAdjustment {
    expected_stock: i32,
    quantity_delta: i32,
    reason: String,
    idempotency_key: Uuid,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaleLine {
    product_id: Uuid,
    quantity: i32,
    expected_unit_price_cents: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sale {
    lines: Vec<SaleLine>,
    idempotency_key: Option<Uuid>,
    #[serde(default = "cash")]
    payment_method: String,
    #[serde(default)]
    discount_cents: i64,
    #[serde(default)]
    tax_cents: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refund {
    #[serde(default)]
    note: String,
}
fn cash() -> String {
    "cash".into()
}
async fn ctx(
    s: &AppState,
    h: &axum::http::HeaderMap,
    write: bool,
) -> Result<AuthContext, ApiError> {
    if write {
        require_trusted_origin(h, &s.app_origin)?;
    }
    let c = authenticated_context(&s.pool, h).await?;
    require_capability(&c, access::POS_MANAGE)?;
    Ok(c)
}
pub async fn list(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, false).await?;
    let products=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'sku',sku,'name',name,'price_cents',price_cents,'stock_qty',stock_qty,'is_active',is_active,'version',version) FROM pos_products WHERE company_id=$1 ORDER BY name").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let sales=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'receipt_number',receipt_number,'status',status,'subtotal_cents',subtotal_cents,'discount_cents',discount_cents,'tax_cents',tax_cents,'total_cents',total_cents,'payment_method',payment_method,'created_at',created_at,'sale_journal_id',sale_journal_id,'refund_journal_id',refund_journal_id) FROM pos_sales WHERE company_id=$1 ORDER BY created_at DESC LIMIT 100").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let movements=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',m.id,'product_name',p.name,'sku',p.sku,'kind',m.kind,'quantity_delta',m.quantity_delta,'balance_after',m.balance_after,'reason',m.reason,'created_at',m.created_at) FROM pos_stock_movements m JOIN pos_products p ON p.id=m.product_id AND p.company_id=m.company_id WHERE m.company_id=$1 ORDER BY m.created_at DESC,m.id DESC LIMIT 100").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(Json(
        json!({"products":products,"sales":sales,"stock_movements":movements}),
    ))
}
pub async fn product(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Product>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.sku.trim().is_empty()
        || b.sku.chars().count() > 100
        || b.name.trim().is_empty()
        || b.name.chars().count() > 180
        || b.price_cents < 0
        || b.stock_qty < 0
    {
        return Err(ApiError::BadRequest("invalid product"));
    }
    let id = Uuid::now_v7();
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    let inserted = sqlx::query("INSERT INTO pos_products(id,company_id,sku,name,price_cents,stock_qty) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(company_id,sku) DO NOTHING").bind(id).bind(c.company_id).bind(b.sku.trim()).bind(b.name.trim()).bind(b.price_cents).bind(b.stock_qty).execute(&mut *tx).await.map_err(database_error)?.rows_affected();
    if inserted == 0 {
        return Err(ApiError::BadRequest("product SKU already exists"));
    }
    sqlx::query("INSERT INTO pos_stock_movements(id,company_id,product_id,kind,quantity_delta,balance_after,actor_id) VALUES($1,$2,$3,'opening',$4,$5,$6)")
        .bind(Uuid::now_v7()).bind(c.company_id).bind(id).bind(i64::from(b.stock_qty)).bind(b.stock_qty).bind(c.user_id).execute(&mut *tx).await.map_err(database_error)?;
    people::audit(
        &mut tx,
        &c,
        id,
        "pos.product_created",
        json!({"initial_stock":b.stock_qty}),
    )
    .await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"id":id})))
}
pub async fn update_product(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<UpdateProduct>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.sku.trim().is_empty()
        || b.sku.chars().count() > 100
        || b.name.trim().is_empty()
        || b.name.chars().count() > 180
        || b.price_cents < 0
        || b.version < 1
    {
        return Err(ApiError::BadRequest("invalid product"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    let old=sqlx::query_as::<_,(String,String,i64,bool,i64)>("SELECT sku,name,price_cents,is_active,version FROM pos_products WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(c.company_id).bind(id).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::BadRequest("product not found"))?;
    if old.4 != b.version {
        return Err(ApiError::Conflict("product changed; refresh before saving"));
    }
    let changed=sqlx::query_scalar::<_,i64>("UPDATE pos_products SET sku=$1,name=$2,price_cents=$3,is_active=$4,version=version+1 WHERE company_id=$5 AND id=$6 RETURNING version")
        .bind(b.sku.trim()).bind(b.name.trim()).bind(b.price_cents).bind(b.is_active).bind(c.company_id).bind(id).fetch_one(&mut *tx).await;
    let version = match changed {
        Ok(v) => v,
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("23505") => {
            return Err(ApiError::Conflict("product SKU already exists"));
        }
        Err(e) => return Err(database_error(e)),
    };
    people::audit(&mut tx,&c,id,"pos.product_updated",json!({"before":{"sku":old.0,"name":old.1,"price_cents":old.2,"is_active":old.3},"after":{"sku":b.sku.trim(),"name":b.name.trim(),"price_cents":b.price_cents,"is_active":b.is_active},"version":version})).await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"id":id,"version":version})))
}
pub async fn adjust_stock(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(product_id): Path<Uuid>,
    Json(b): Json<StockAdjustment>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    let reason = b.reason.trim();
    if b.expected_stock < 0
        || b.quantity_delta == 0
        || reason.is_empty()
        || reason.chars().count() > 500
    {
        return Err(ApiError::BadRequest("invalid stock adjustment"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    // Serialize keys per tenant before checking the idempotency record.
    people::lock_company(&mut tx, c.company_id).await?;
    let existing = sqlx::query_as::<_, (Uuid, Uuid, i64, i32, String, Option<Uuid>)>(
        "SELECT id,product_id,quantity_delta,balance_after,reason,actor_id FROM pos_stock_movements WHERE company_id=$1 AND adjustment_key=$2",
    ).bind(c.company_id).bind(b.idempotency_key).fetch_optional(&mut *tx).await.map_err(database_error)?;
    if let Some((id, prior_product, delta, balance, prior_reason, actor)) = existing {
        if prior_product != product_id
            || delta != i64::from(b.quantity_delta)
            || i64::from(balance) - delta != i64::from(b.expected_stock)
            || prior_reason != reason
            || actor != Some(c.user_id)
        {
            return Err(ApiError::Conflict(
                "adjustment key already used for a different request",
            ));
        }
        tx.commit().await.map_err(database_error)?;
        return Ok(Json(json!({"id":id,"stock_qty":balance,"duplicate":true})));
    }
    let current = sqlx::query_scalar::<_, i32>(
        "SELECT stock_qty FROM pos_products WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(product_id)
    .bind(c.company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(database_error)?
    .ok_or(ApiError::BadRequest("product not found"))?;
    if current != b.expected_stock {
        return Err(ApiError::Conflict(
            "stock changed; refresh before adjusting",
        ));
    }
    let balance = current
        .checked_add(b.quantity_delta)
        .filter(|value| *value >= 0)
        .ok_or(ApiError::BadRequest("invalid resulting stock"))?;
    sqlx::query("UPDATE pos_products SET stock_qty=$1 WHERE id=$2 AND company_id=$3")
        .bind(balance)
        .bind(product_id)
        .bind(c.company_id)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO pos_stock_movements(id,company_id,product_id,kind,quantity_delta,balance_after,actor_id,reason,adjustment_key) VALUES($1,$2,$3,'adjustment',$4,$5,$6,$7,$8)")
        .bind(id).bind(c.company_id).bind(product_id).bind(i64::from(b.quantity_delta)).bind(balance).bind(c.user_id).bind(reason).bind(b.idempotency_key).execute(&mut *tx).await.map_err(database_error)?;
    people::audit(
        &mut tx,
        &c,
        product_id,
        "pos.stock_adjusted",
        json!({"movement_id":id,"quantity_delta":b.quantity_delta,"balance_after":balance}),
    )
    .await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"id":id,"stock_qty":balance,"duplicate":false})))
}
pub async fn sale(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Sale>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.lines.is_empty()
        || b.lines.len() > 200
        || b.lines.iter().any(|x| x.quantity <= 0)
        || b.discount_cents < 0
        || b.tax_cents < 0
        || b.payment_method.trim().is_empty()
        || b.payment_method.chars().count() > 80
    {
        return Err(ApiError::BadRequest("invalid sale"));
    }
    let mut quantities = BTreeMap::<Uuid, (i32, Option<i64>)>::new();
    for line in b.lines {
        let entry = quantities
            .entry(line.product_id)
            .or_insert((0, line.expected_unit_price_cents));
        if entry.1 != line.expected_unit_price_cents
            || line.expected_unit_price_cents.is_some_and(|p| p < 0)
        {
            return Err(ApiError::BadRequest("inconsistent expected price"));
        }
        entry.0 = entry
            .0
            .checked_add(line.quantity)
            .ok_or(ApiError::BadRequest("invalid sale quantity"))?;
    }
    let snapshot = json!({"lines": quantities.iter().map(|(product,(quantity,price))| { let mut item=json!({"product_id":product,"quantity":quantity}); if let Some(price)=price { item["expected_unit_price_cents"]=json!(price); } item }).collect::<Vec<_>>(), "payment_method":b.payment_method.trim(), "discount_cents":b.discount_cents,"tax_cents":b.tax_cents});
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    if let Some(key) = b.idempotency_key {
        let prior = sqlx::query_as::<_, (Uuid, String, i64, i64, i64, i64, Value, Option<Uuid>)>("SELECT id,receipt_number,subtotal_cents,discount_cents,tax_cents,total_cents,request_snapshot,cashier_id FROM pos_sales WHERE company_id=$1 AND idempotency_key=$2")
            .bind(c.company_id).bind(key).fetch_optional(&mut *tx).await.map_err(database_error)?;
        if let Some((id, receipt, subtotal, discount, tax, total, previous, cashier)) = prior {
            if previous != snapshot || cashier != Some(c.user_id) {
                return Err(ApiError::Conflict(
                    "sale key already used for a different request",
                ));
            }
            tx.commit().await.map_err(database_error)?;
            return Ok(Json(
                json!({"id":id,"receipt_number":receipt,"subtotal_cents":subtotal,"discount_cents":discount,"tax_cents":tax,"total_cents":total,"duplicate":true}),
            ));
        }
    }
    let mut lines = Vec::new();
    let mut total = 0i64;
    for (product_id, (quantity, expected_price)) in quantities {
        let row=sqlx::query_as::<_,(String,i64,i32)>("SELECT name,price_cents,stock_qty FROM pos_products WHERE id=$1 AND company_id=$2 AND is_active FOR UPDATE").bind(product_id).bind(c.company_id).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::BadRequest("product not found"))?;
        if expected_price.is_some_and(|price| price != row.1) {
            return Err(ApiError::Conflict(
                "product price changed; refresh cart before checkout",
            ));
        }
        if row.2 < quantity {
            return Err(ApiError::BadRequest("insufficient stock"));
        }
        let line_total = row
            .1
            .checked_mul(i64::from(quantity))
            .ok_or(ApiError::BadRequest("sale total too large"))?;
        total = total
            .checked_add(line_total)
            .ok_or(ApiError::BadRequest("sale total too large"))?;
        lines.push((product_id, row.0, row.1, quantity, line_total));
    }
    if b.discount_cents > total {
        return Err(ApiError::BadRequest("discount exceeds subtotal"));
    }
    let subtotal = total;
    total = (subtotal - b.discount_cents)
        .checked_add(b.tax_cents)
        .ok_or(ApiError::BadRequest("sale total too large"))?;
    let id = Uuid::now_v7();
    let receipt = format!("POS-{}", id.simple());
    sqlx::query("INSERT INTO pos_sales(id,company_id,receipt_number,subtotal_cents,discount_cents,tax_cents,total_cents,payment_method,cashier_id,idempotency_key,request_snapshot) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)").bind(id).bind(c.company_id).bind(&receipt).bind(subtotal).bind(b.discount_cents).bind(b.tax_cents).bind(total).bind(b.payment_method.trim()).bind(c.user_id).bind(b.idempotency_key).bind(b.idempotency_key.map(|_| snapshot)).execute(&mut *tx).await.map_err(database_error)?;
    for (product_id, name, price, quantity, line_total) in lines {
        let balance: i32 = sqlx::query_scalar("UPDATE pos_products SET stock_qty=stock_qty-$1 WHERE id=$2 AND company_id=$3 RETURNING stock_qty")
            .bind(quantity).bind(product_id).bind(c.company_id).fetch_one(&mut *tx).await.map_err(database_error)?;
        sqlx::query("INSERT INTO pos_stock_movements(id,company_id,product_id,sale_id,kind,quantity_delta,balance_after,actor_id) VALUES($1,$2,$3,$4,'sale',$5,$6,$7)")
            .bind(Uuid::now_v7()).bind(c.company_id).bind(product_id).bind(id).bind(-i64::from(quantity)).bind(balance).bind(c.user_id).execute(&mut *tx).await.map_err(database_error)?;
        sqlx::query("INSERT INTO pos_sale_lines(id,sale_id,product_id,product_name,quantity,unit_price_cents,total_cents) VALUES($1,$2,$3,$4,$5,$6,$7)").bind(Uuid::now_v7()).bind(id).bind(product_id).bind(name).bind(quantity).bind(price).bind(line_total).execute(&mut *tx).await.map_err(database_error)?;
    }
    let journal = pos_ledger::post_sale(
        &mut tx,
        &c,
        id,
        &receipt,
        b.payment_method.trim(),
        subtotal,
        b.discount_cents,
        b.tax_cents,
        total,
    )
    .await?;
    if let Some(journal) = journal {
        sqlx::query("UPDATE pos_sales SET sale_journal_id=$1 WHERE company_id=$2 AND id=$3")
            .bind(journal)
            .bind(c.company_id)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(database_error)?;
    }
    people::audit(
        &mut tx,
        &c,
        id,
        "pos.sale_created",
        json!({"total_cents":total}),
    )
    .await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(
        json!({"id":id,"receipt_number":receipt,"subtotal_cents":subtotal,"discount_cents":b.discount_cents,"tax_cents":b.tax_cents,"total_cents":total,"duplicate":false}),
    ))
}
pub async fn refund(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<Refund>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.note.len() > 1000 {
        return Err(ApiError::BadRequest("refund note too long"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    let changed=sqlx::query("UPDATE pos_sales SET status='refunded',refunded_at=NOW(),refunded_by=$1,refund_note=$2 WHERE id=$3 AND company_id=$4 AND status='paid'").bind(c.user_id).bind(b.note.trim()).bind(id).bind(c.company_id).execute(&mut *tx).await.map_err(database_error)?.rows_affected();
    if changed == 0 {
        return Err(ApiError::BadRequest("sale not found or already refunded"));
    }
    let original = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT sale_journal_id FROM pos_sales WHERE id=$1 AND company_id=$2",
    )
    .bind(id)
    .bind(c.company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(database_error)?;
    if let Some(original) = original {
        let reversal = pos_ledger::reverse_sale(&mut tx, &c, id, original).await?;
        sqlx::query("UPDATE pos_sales SET refund_journal_id=$1 WHERE id=$2 AND company_id=$3")
            .bind(reversal)
            .bind(id)
            .bind(c.company_id)
            .execute(&mut *tx)
            .await
            .map_err(database_error)?;
    }
    let lines = sqlx::query_as::<_, (Option<Uuid>, i64)>(
        "SELECT product_id,SUM(quantity)::bigint FROM pos_sale_lines WHERE sale_id=$1 AND product_id IS NOT NULL GROUP BY product_id ORDER BY product_id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await
    .map_err(database_error)?;
    for (product, quantity) in lines {
        if let Some(product_id) = product {
            let balance: Option<i32> = sqlx::query_scalar("UPDATE pos_products SET stock_qty=(stock_qty::bigint+$1)::int WHERE id=$2 AND company_id=$3 AND stock_qty::bigint+$1 <= 2147483647 RETURNING stock_qty")
                .bind(quantity).bind(product_id).bind(c.company_id).fetch_optional(&mut *tx).await.map_err(database_error)?;
            let balance = balance.ok_or(ApiError::BadRequest(
                "refund would exceed stock limit or product is missing",
            ))?;
            sqlx::query("INSERT INTO pos_stock_movements(id,company_id,product_id,sale_id,kind,quantity_delta,balance_after,actor_id) VALUES($1,$2,$3,$4,'refund',$5,$6,$7)")
                .bind(Uuid::now_v7()).bind(c.company_id).bind(product_id).bind(id).bind(quantity).bind(balance).bind(c.user_id).execute(&mut *tx).await.map_err(database_error)?;
        }
    }
    people::audit(&mut tx, &c, id, "pos.sale_refunded", json!({})).await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"ok":true})))
}

/// A server-rendered receipt is stable after the sale, unlike re-rendering a
/// browser popup from an abbreviated list response.
pub async fn receipt_pdf(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h, false).await?;
    let sale = sqlx::query_as::<_, (String, String, i64, i64, i64, i64, String, String)>(
        "SELECT receipt_number,status,subtotal_cents,discount_cents,tax_cents,total_cents,payment_method,created_at::text
         FROM pos_sales WHERE id=$1 AND company_id=$2",
    )
    .bind(id)
    .bind(c.company_id)
    .fetch_optional(&s.pool)
    .await
    .map_err(database_error)?
    .ok_or(ApiError::BadRequest("sale not found"))?;
    let lines = sqlx::query_as::<_, (String, i32, i64, i64)>(
        "SELECT product_name,quantity,unit_price_cents,total_cents FROM pos_sale_lines WHERE sale_id=$1 ORDER BY id",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await
    .map_err(database_error)?;
    let mut content = vec![
        format!("Receipt: {}", sale.0),
        format!("Status: {} | Payment: {}", sale.1, sale.6),
        format!("Created: {}", sale.7),
        String::new(),
    ];
    content.extend(lines.into_iter().map(|(name, quantity, price, total)| {
        format!(
            "{name} — {quantity} x Rp {} = Rp {}",
            format_cents(price),
            format_cents(total)
        )
    }));
    content.extend([
        String::new(),
        format!("Subtotal: Rp {}", format_cents(sale.2)),
        format!("Discount: Rp {}", format_cents(sale.3)),
        format!("Tax: Rp {}", format_cents(sale.4)),
        format!("TOTAL: Rp {}", format_cents(sale.5)),
    ]);
    Ok(crate::reports::pdf_response(
        &format!("{}-receipt.pdf", sale.0),
        "PasPapan POS receipt",
        content,
    ))
}

fn format_cents(value: i64) -> String {
    format!("{}.{:02}", value / 100, value % 100)
}

#[cfg(test)]
mod tests {
    use super::format_cents;
    #[test]
    fn receipt_converts_cents_to_rupiah_without_rounding() {
        assert_eq!(format_cents(150001), "1500.01");
        assert_eq!(format_cents(i64::MAX), "92233720368547758.07");
    }
}
