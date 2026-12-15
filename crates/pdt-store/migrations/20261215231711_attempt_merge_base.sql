-- The base branch the user confirmed with their Merge… of a pull request retargeted from the attempt's base (PDT-883):
-- a held merge, or a merge again, may merge into it while the pull request still targets it.
ALTER TABLE attempts ADD COLUMN merge_base TEXT;
