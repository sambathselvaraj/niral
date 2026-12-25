-- A granted connection now lets designers choose tables even if they may not write code. Grants
-- that had no effect until now were not given with that in mind.
DELETE FROM connection_grants g USING users u
WHERE u.id = g.user_id AND NOT (u.role = 'designer' AND u.can_write_code);
