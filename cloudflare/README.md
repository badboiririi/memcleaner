# Publishing updates

MemCleaner uses Cloudflare Workers Free and D1. The Worker serves `latest.json` and the versioned EXE as static assets. Its only write endpoint records opted-in first launches.

## First deployment

Sign in with `cf auth login` on a Workers Free account. Create a D1 database and keep its UUID. Run these commands from the repository root.

```powershell
cf d1 create --name memcleaner-installs
cf d1 query YOUR_DATABASE_UUID --sql (Get-Content -Raw cloudflare/schema.sql)
```

The official build uses the hostname in `src/service.rs`. If you host a fork, set it to the Worker hostname on your account before building.

## Each release

Set the new `version` in `Cargo.toml` and update `Cargo.lock`. Run the script below on Windows to check the account, build the EXE, and publish it to Cloudflare with the matching version, size, and SHA-256. The script prints the path of the versioned EXE for use on GitHub Releases.

```powershell
.\cloudflare\publish.ps1 -DatabaseId YOUR_DATABASE_UUID
```

In **Cloudflare → D1 → memcleaner-installs → Console**, run this query to view the count of opted-in Windows user profiles that have reported.

```sql
SELECT COUNT(*) AS opted_in_launches FROM installs;
```

Workers Free rejects requests over its invocation quota. D1 Free rejects operations after it reaches its limits. The deployment script requires an account with no active subscriptions. [Workers limits](https://developers.cloudflare.com/workers/platform/limits/) · [D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)
