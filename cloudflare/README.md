# Publishing updates

MemCleaner uses Cloudflare Workers Free and D1. The Worker serves `latest.json` and the versioned EXE as static assets. Its only write endpoint records opted-in first launches.

## First deployment

Sign in with `cf auth login` on a Workers Free account. Create a D1 database and keep its UUID. Run these commands from the repository root.

```powershell
cf d1 create --name memcleaner-installs
cf d1 query YOUR_DATABASE_UUID --sql (Get-Content -Raw cloudflare/schema.sql)
```

The official build uses the hostname in `src/service.rs` and the public key in `cloudflare/update-signing-public.cng`. A fork needs its own Worker hostname and signing key. Sign releases on Windows with PowerShell 7 under the Windows account that owns the `MemCleaner.UpdateSigning.v1` key. Keep access to that key for future releases. Existing installs trust its public key.

## Each release

Set the new `version` in `Cargo.toml` and update `Cargo.lock`. Run the script below to check the account, build the EXE, sign the version information, and publish both files to Cloudflare. The script prints the path of the versioned EXE for use on GitHub Releases.

```powershell
.\cloudflare\publish.ps1 -DatabaseId YOUR_DATABASE_UUID
```

In **Cloudflare → D1 → memcleaner-installs → Console**, run this query to view the count of opted-in Windows user profiles that have reported.

```sql
SELECT COUNT(*) AS opted_in_launches FROM installs;
```

Workers Free rejects requests over its invocation quota. D1 Free rejects operations after it reaches its limits. The deployment script requires an account with no active subscriptions. [Workers limits](https://developers.cloudflare.com/workers/platform/limits/) · [D1 pricing](https://developers.cloudflare.com/d1/platform/pricing/)
