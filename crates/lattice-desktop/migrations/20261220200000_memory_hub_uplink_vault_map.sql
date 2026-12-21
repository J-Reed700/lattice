-- Map local auto-uplink spaces to an optional remote Memory Hub vault ID.
ALTER TABLE hub_uplink_spaces
    ADD COLUMN remote_vault_id TEXT;
