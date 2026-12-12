-- When an undone change was undone (#1588), for "Undone by you at 10:53". Written with
-- `status = 'undone'` by every undo; NULL for rows that were never undone and for rows undone
-- before this column existed. Like `status`, it may move after the row is written.
ALTER TABLE changes ADD COLUMN undone_at INTEGER;
