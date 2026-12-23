-- The person's own name, collected at sign-up (passwordless sign-in gives WorkOS
-- no name). Ghostpost owns these; provider names only fill them when empty.
ALTER TABLE users
  ADD COLUMN IF NOT EXISTS first_name text
    CONSTRAINT users_first_name_length CHECK (char_length(first_name) BETWEEN 1 AND 100),
  ADD COLUMN IF NOT EXISTS last_name text
    CONSTRAINT users_last_name_length CHECK (char_length(last_name) BETWEEN 1 AND 100);
