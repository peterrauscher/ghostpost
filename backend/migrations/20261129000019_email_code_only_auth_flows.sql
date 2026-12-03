-- Sign-in is email-code only; the hosted AuthKit (PKCE) flow is gone.
-- Hosted flows were the only rows without an email; they are short-lived
-- single-use login attempts, so drop them before requiring email.
DELETE FROM auth_flows WHERE email IS NULL;

ALTER TABLE auth_flows
  DROP COLUMN code_verifier_hash,
  DROP COLUMN code_verifier_enc,
  DROP COLUMN redirect_uri,
  ALTER COLUMN email SET NOT NULL;
