ALTER TABLE collaboration_thread_members ADD CONSTRAINT collaboration_members_scope_unique UNIQUE (thread_id, company_id, user_id);
ALTER TABLE collaboration_messages ADD CONSTRAINT collaboration_messages_scope_unique UNIQUE (id, thread_id, company_id);

CREATE TABLE collaboration_message_mentions (
    company_id UUID NOT NULL,
    thread_id UUID NOT NULL,
    message_id UUID NOT NULL,
    user_id UUID NOT NULL,
    PRIMARY KEY (message_id, user_id),
    FOREIGN KEY (message_id, thread_id, company_id) REFERENCES collaboration_messages(id, thread_id, company_id) ON DELETE CASCADE,
    FOREIGN KEY (thread_id, company_id, user_id) REFERENCES collaboration_thread_members(thread_id, company_id, user_id) ON DELETE CASCADE
);
CREATE INDEX collaboration_mentions_user_idx ON collaboration_message_mentions(company_id, user_id, message_id);
