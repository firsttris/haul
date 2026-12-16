-- Multihoster accounts (debrid services): the domains they download from, as a JSON list.
ALTER TABLE accounts ADD COLUMN hosts TEXT;
