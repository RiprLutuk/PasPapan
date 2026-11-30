-- Capture the current balance as a baseline; no historical transactions are invented.
CREATE TABLE pos_stock_movements (
    id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    product_id UUID NOT NULL REFERENCES pos_products(id) ON DELETE RESTRICT,
    sale_id UUID REFERENCES pos_sales(id) ON DELETE RESTRICT,
    kind TEXT NOT NULL CHECK (kind IN ('opening', 'sale', 'refund')),
    quantity_delta BIGINT NOT NULL,
    balance_after INTEGER NOT NULL CHECK (balance_after >= 0),
    actor_id UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((kind = 'opening' AND sale_id IS NULL AND quantity_delta >= 0)
        OR (kind = 'sale' AND sale_id IS NOT NULL AND quantity_delta < 0)
        OR (kind = 'refund' AND sale_id IS NOT NULL AND quantity_delta > 0)),
    UNIQUE(product_id, sale_id, kind)
);
CREATE INDEX pos_stock_movements_company_product_idx ON pos_stock_movements(company_id, product_id, created_at DESC, id DESC);
INSERT INTO pos_stock_movements(id, company_id, product_id, kind, quantity_delta, balance_after)
SELECT gen_random_uuid(), company_id, id, 'opening', stock_qty, stock_qty FROM pos_products;
