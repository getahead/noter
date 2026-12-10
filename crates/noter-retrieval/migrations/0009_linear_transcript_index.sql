-- Migration 5's triggers looked at every live line of the call on each transcript write (#1589):
-- O(n) per line, O(n^2) per call. The index stays as they left it: while a call has an archive
-- line, none of its live lines is indexed. So the live lines go once, with the call's first
-- archive line, and come back once, when its last archive line goes. The `WHEN` clauses run
-- before any scan; the same guard inside the statements did not stop SQLite reading every line.

DROP TRIGGER segments_fts_insert;
DROP TRIGGER segments_fts_update;
DROP TRIGGER segments_fts_delete;

CREATE TRIGGER segments_fts_insert AFTER INSERT ON segments BEGIN
  INSERT INTO segments_fts (rowid, body)
    SELECT new.rowid, ' ' || noter_word_boundaries(new.text_norm)
    WHERE new.pass = 'archive' OR NOT EXISTS (
      SELECT 1 FROM segments WHERE call_id = new.call_id AND pass = 'archive'
    );
END;

CREATE TRIGGER segments_fts_first_archive AFTER INSERT ON segments
WHEN new.pass = 'archive' AND NOT EXISTS (
  SELECT 1 FROM segments WHERE call_id = new.call_id AND pass = 'archive' AND rowid <> new.rowid
) BEGIN
  DELETE FROM segments_fts WHERE rowid IN (
    SELECT rowid FROM segments WHERE call_id = new.call_id AND pass = 'live'
  );
END;

CREATE TRIGGER segments_fts_update AFTER UPDATE OF text_norm, pass ON segments BEGIN
  DELETE FROM segments_fts WHERE rowid = old.rowid;
  INSERT INTO segments_fts (rowid, body)
    SELECT new.rowid, ' ' || noter_word_boundaries(new.text_norm)
    WHERE new.pass = 'archive' OR NOT EXISTS (
      SELECT 1 FROM segments WHERE call_id = new.call_id AND pass = 'archive'
    );
END;

CREATE TRIGGER segments_fts_update_first_archive AFTER UPDATE OF text_norm, pass ON segments
WHEN new.pass = 'archive' AND NOT EXISTS (
  SELECT 1 FROM segments WHERE call_id = new.call_id AND pass = 'archive' AND rowid <> new.rowid
) BEGIN
  DELETE FROM segments_fts WHERE rowid IN (
    SELECT rowid FROM segments WHERE call_id = new.call_id AND pass = 'live'
  );
END;

CREATE TRIGGER segments_fts_delete AFTER DELETE ON segments BEGIN
  DELETE FROM segments_fts WHERE rowid = old.rowid;
END;

CREATE TRIGGER segments_fts_last_archive AFTER DELETE ON segments
WHEN old.pass = 'archive' AND NOT EXISTS (
  SELECT 1 FROM segments WHERE call_id = old.call_id AND pass = 'archive'
) BEGIN
  INSERT INTO segments_fts (rowid, body)
    SELECT rowid, ' ' || noter_word_boundaries(text_norm)
    FROM segments
    WHERE call_id = old.call_id AND pass = 'live';
END;
