-- Drop legacy Account Manager table (accounts and DPAPI session blobs are no longer stored).
DROP TABLE IF EXISTS accounts;
