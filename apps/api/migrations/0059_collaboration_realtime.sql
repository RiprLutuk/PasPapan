-- A notification contains identifiers only, never message content. PostgreSQL
-- publishes NOTIFY on commit, including changes from another API instance.
CREATE FUNCTION notify_collaboration_change() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE tenant UUID; room UUID;
BEGIN
    tenant := COALESCE(NEW.company_id, OLD.company_id);
    IF TG_TABLE_NAME = 'collaboration_threads' THEN
        room := COALESCE(NEW.id, OLD.id);
    ELSE
        room := COALESCE(NEW.thread_id, OLD.thread_id);
    END IF;
    PERFORM pg_notify('paspapan_collaboration', json_build_object('company_id', tenant, 'thread_id', room)::text);
    RETURN COALESCE(NEW, OLD);
END $$;
CREATE TRIGGER collaboration_threads_notify AFTER INSERT OR UPDATE OR DELETE ON collaboration_threads FOR EACH ROW EXECUTE FUNCTION notify_collaboration_change();
CREATE TRIGGER collaboration_messages_notify AFTER INSERT OR UPDATE OR DELETE ON collaboration_messages FOR EACH ROW EXECUTE FUNCTION notify_collaboration_change();
CREATE TRIGGER collaboration_meetings_notify AFTER INSERT OR UPDATE OR DELETE ON collaboration_meetings FOR EACH ROW EXECUTE FUNCTION notify_collaboration_change();
