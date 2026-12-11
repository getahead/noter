ALTER TABLE segments ADD COLUMN release_revision BLOB;
CREATE TRIGGER segments_release_insert AFTER INSERT ON segments
BEGIN
  UPDATE segments SET release_revision = randomblob(16) WHERE id = NEW.id;
END;
CREATE TRIGGER segments_release_update AFTER UPDATE OF
  text, speaker_id, channel, pass, t0_ms, t1_ms, corrections, words_path ON segments
BEGIN
  UPDATE segments SET release_revision = randomblob(16) WHERE id = NEW.id;
END;
UPDATE segments SET release_revision = randomblob(16);
