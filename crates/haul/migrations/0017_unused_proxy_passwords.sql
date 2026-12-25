-- Without a user name a proxy's saved password was never sent, and it may be left over from another
-- address. From now on it is sent, so what is there goes, once. A password inside the address stays.
UPDATE proxies SET password = NULL WHERE trim(coalesce(username, '')) = '';
