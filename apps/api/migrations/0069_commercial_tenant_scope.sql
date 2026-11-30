-- Block new cross-tenant references without deleting historical anomalies.
ALTER TABLE commercial_customers ADD CONSTRAINT commercial_customers_id_company_unique UNIQUE(id,company_id);
ALTER TABLE commercial_documents ADD CONSTRAINT commercial_documents_id_company_unique UNIQUE(id,company_id);
ALTER TABLE commercial_documents ADD CONSTRAINT commercial_documents_customer_tenant_fk FOREIGN KEY(counterparty_id,company_id) REFERENCES commercial_customers(id,company_id) NOT VALID;
ALTER TABLE commercial_payments ADD CONSTRAINT commercial_payments_document_tenant_fk FOREIGN KEY(document_id,company_id) REFERENCES commercial_documents(id,company_id) NOT VALID;
