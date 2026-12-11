-- New installs by install week: how many are seen at each age, and how many have recorded.
-- Run (API token needs Account Analytics Read):
--   curl "https://api.cloudflare.com/client/v4/accounts/$CF_ACCOUNT_ID/analytics_engine/sql" \
--     -H "Authorization: Bearer $CF_API_TOKEN" \
--     --data-binary @server-updates/scripts/install-funnel.sql
-- blob1 = weekly client id, blob2 = platform, blob4 = week installed, blob5 = age, blob6 = recorded.
-- The id changes every week, so read each age row against the same install week's 0-6 row.
-- Analytics Engine keeps about three months.
SELECT installed, platform, age, count() AS installs, sum(recorded) AS have_recorded
FROM (
  SELECT blob4 AS installed, blob2 AS platform, blob5 AS age, blob1 AS client,
         max(if(blob6 = 'yes', 1, 0)) AS recorded
  FROM whimbrel_clients
  WHERE blob4 != '' AND timestamp > NOW() - INTERVAL '90' DAY
  GROUP BY installed, platform, age, client
)
GROUP BY installed, platform, age
ORDER BY installed DESC, platform, age
