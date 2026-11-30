ALTER TABLE pos_stock_movements DROP CONSTRAINT pos_stock_movements_kind_check;
ALTER TABLE pos_stock_movements DROP CONSTRAINT pos_stock_movements_check;
ALTER TABLE pos_stock_movements ADD COLUMN reason TEXT NOT NULL DEFAULT '' CHECK (length(reason) <= 500);
ALTER TABLE pos_stock_movements ADD COLUMN adjustment_key UUID;
ALTER TABLE pos_stock_movements ADD CONSTRAINT pos_stock_movement_kind_check CHECK (
    (kind = 'opening' AND sale_id IS NULL AND quantity_delta >= 0 AND adjustment_key IS NULL)
    OR (kind = 'sale' AND sale_id IS NOT NULL AND quantity_delta < 0 AND adjustment_key IS NULL)
    OR (kind = 'refund' AND sale_id IS NOT NULL AND quantity_delta > 0 AND adjustment_key IS NULL)
    OR (kind = 'adjustment' AND sale_id IS NULL AND quantity_delta <> 0 AND adjustment_key IS NOT NULL AND length(trim(reason)) > 0)
);
CREATE UNIQUE INDEX pos_stock_adjustment_key_idx ON pos_stock_movements(company_id, adjustment_key) WHERE adjustment_key IS NOT NULL;
