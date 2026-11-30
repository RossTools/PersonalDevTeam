-- Which occurrence of an item a snooze is for (a waiting session's notification): the item's id is fixed, so a new
-- occurrence under it ends the snooze. NULL: the item has one occurrence only.
ALTER TABLE inbox_snoozes ADD COLUMN occurrence TEXT;
