# Setup guide

For administrators: how to install Niral, let people sign in, connect databases, send reports by email and
turn on AI. How to make a report is in the [user guide](user-guide.md).

## The steps

| Step | Where | Needed |
| --- | --- | --- |
| 1. [Install Niral](#install-niral) | on the server | always |
| 2. [Give it an address with HTTPS](#let-other-computers-in) | on the server | when others use it |
| 3. [Set up sign-in](#sign-in-with-google-microsoft-or-zoho) with Google, Microsoft or Zoho | *Sign-in* | if you want it |
| 4. [Set up email](#send-reports-by-email) | *Email* in Niral | to send reports on a schedule |
| 5. [Connect databases](#connect-a-database) | *Connections* | for reports from a database |
| 6. [Add people, groups and folders](#people-groups-and-folders) | *People*, *Groups* | always |
| 7. [Turn on AI](#turn-on-ai) | *AI* | if you want it |
| 8. [Make backups](#backups) | on the server | always |

Do step 2 before step 3. Google, Microsoft and Zoho have to know the final address.

### What to have ready

| For | What | Where it comes from |
| --- | --- | --- |
| Installing | two random keys | you make them with `openssl` |
| The address | a name such as `reports.example.com` that leads to the server | whoever manages your domain |
| Google sign-in | client ID, client secret | [Google Cloud](#google) |
| Microsoft sign-in | application ID, client secret, tenant ID | [Microsoft Entra](#microsoft) |
| Zoho sign-in | client ID, client secret, data center | [Zoho API Console](#zoho) |
| Email | mail server, username, password | [your mail provider](#send-reports-by-email) |
| Email through Microsoft 365 | a mailbox, application ID, client secret, tenant ID | [Entra and Exchange](#microsoft-365-without-a-password) |
| AI in the designer | an API key, or credentials for Amazon Bedrock | [the provider](#turn-on-ai) |
| Each database | server, database name, a login that can only read | whoever manages the database |

**Keep all of these secret,** except for client, application and tenant IDs. Never put them in an email, a chat or a
code repository.

## Install Niral

You need a server with Docker and Compose, and a 64-bit Intel, AMD or ARM processor.

**1. Make a folder for Niral,** and get the file that describes it to Docker. Run all later commands in this folder too.

```sh
mkdir niral && cd niral
curl -fLO https://github.com/sambathselvaraj/niral/releases/latest/download/docker-compose.yml
```

**2. Make the settings file `.env`** with a database password and a secret key. This does nothing if there is one already:

```sh
[ -e .env ] || (umask 077; {
  echo "REPORTER_DB_PASSWORD=$(openssl rand -hex 24)"
  echo "REPORTER_SECRET_KEY=$(openssl rand -base64 32)"
} > .env)
```

- **Set the database password before the first start.** Changing it here later does not change it in the database.
- **Keep a copy of the secret key** in a password manager. It encrypts the passwords of connections and the client
  secrets of sign-in services. Without it, all of them have to be entered again.

**3. Start it, and make the first administrator.**

```sh
docker compose up -d
docker compose exec app reporter-server create-admin yourname
```

The second command asks for a password of at least 10 characters. Then open [localhost:8080](http://localhost:8080) on the server and
sign in.

- **Keep the name of the folder.** Docker names the stored data after it, and starts empty under another name.
- **After every change of `.env`,** run `docker compose up -d` again.
- **Keep this administrator and its password,** also when everyone uses single sign-on. It is your way in when that does
  not work.

## Let other computers in

Niral answers only on the server itself. Put a web server with HTTPS in front of it.

**1. Tell Niral its address** in `.env`, exactly as people type it, and run `docker compose up -d`:

```sh
REPORTER_PUBLIC_URL=https://reports.example.com
```

**2. Pass the address on to port 8080.** With [Caddy](https://caddyserver.com), which gets the certificate by itself,
this is the whole configuration:

```text
reports.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

With nginx, also set `client_max_body_size 50m;`, or it refuses larger uploads.

- **Do not let the proxy set `X-Frame-Options` or a `Content-Security-Policy`.** Niral sends its own, and others would keep reports from
  [appearing on your websites](user-guide.md#show-a-report-on-your-website).
- **Changes are refused from any other address,** with *The request came from another site*. If you see that, compare
  the address in the browser with `REPORTER_PUBLIC_URL`.
- **When the address changes later,** also change the redirect address at Google, Microsoft and Zoho.

## Sign in with Google, Microsoft or Zoho

People can use the account they have at work. You can turn on one of these services or several. In each case you
register Niral at the provider, and copy the values from there into Niral. No restart is needed.

**Start in Niral.** Open *Sign-in* in the menu, and choose *Set up* next to the service. The dialog shows the **redirect
address**, which the provider asks for. It looks like this, with your own address:

```text
https://reports.example.com/api/sso/callback
```

Copy it from the dialog. It has to be the same at the provider, down to the last letter. Leave the dialog open, and go
on in a new tab.

### Google

You need a Google Workspace organization, and somebody who may make projects in its Google Cloud. Private Google
accounts cannot sign in to Niral.

**1. Open the project.** Go to the [Google Auth Platform](https://console.cloud.google.com/auth/overview). Choose or
make a project at the top, and make sure that it belongs to your organization.

**2. Describe the app.** If you see *Get started*, choose it. Otherwise the same settings are under *Branding* and
*Audience*.

- *App name*: `Niral`
- *User support email* and *contact information*: an address in your organization
- *Audience*: **Internal**. Only people in your organization can then sign in, and Google does not have to verify the
  app. If you cannot choose it, the project does not belong to your organization.
- Under *Branding*, *Authorized domains*: your domain, such as `example.com`

**3. Make the client.** Open *Clients*, and choose *Create client*.

- *Application type*: **Web application**
- *Name*: `Niral`
- *Authorized redirect URIs*: the redirect address from Niral

**4. Copy the client ID and the client secret.** Google shows the whole secret **only now**.

**5. Enter them in Niral:**

| In Niral | From Google |
| --- | --- |
| *Client ID* | ends in `.apps.googleusercontent.com` |
| *Client secret* | the secret |
| *Your domains* | the domains of your Workspace, such as `example.com` |

- **The address needs HTTPS and a real domain name.** Google accepts `http://` only for `localhost`, and no IP
  addresses.
- **New settings can take from 5 minutes to a few hours** to work at Google.
- **Lost the secret?** Open the client, choose *Add secret*, and enter the new one in Niral. When sign-in works, turn
  the old one off with *Disable*, and delete it.

Google's own help: [clients](https://support.google.com/cloud/answer/15549257),
[audience](https://support.google.com/cloud/answer/15549945),
[branding](https://support.google.com/cloud/answer/15549049).

### Microsoft

You need a Microsoft 365 or Entra organization, and at least the role *Application Developer* in it.

**1. Register the app.** Go to the [Microsoft Entra admin center](https://entra.microsoft.com), then *Entra ID*, *App
registrations*, *New registration*.

- *Name*: `Niral`
- *Supported account types*: **Single tenant only**, with the name of your organization
- Choose *Register*.

**2. Copy two IDs** from the *Overview* page that opens: the **Application (client) ID** and the **Directory (tenant)
ID**.

**3. Add the redirect address.** Under *Manage*, open *Authentication*. Choose *Add Redirect URI*, then **Web**. Enter
the redirect address from Niral, and choose *Configure*.

**4. Make the secret.** Open *Certificates & secrets*, *Client secrets*, *New client secret*. Enter a description,
choose how long it is valid, and choose *Add*. Copy the **Value** at once. It is **never shown again**. The *Secret ID*
next to it is not the secret.

**5. Enter them in Niral:**

| In Niral | From Microsoft |
| --- | --- |
| *Application (client) ID* | *Overview* |
| *Client secret* | the *Value* of the secret |
| *Directory (tenant) ID* | *Overview* |

- **The secret expires,** after two years at the latest. Put the date in your calendar. Before then, make a new one and
  enter it under *Sign-in*, or nobody can sign in with Microsoft any more.
- **Everyone in your organization can sign in,** guests included. To choose who may, open *Entra ID*, *Enterprise apps*,
  Niral, *Properties*, and set *Assignment required?* to *Yes*. Then add people under *Users and groups*. Microsoft then
  also wants an administrator to agree to the app for everyone (*admin consent*).
- **Do not delete the registration.** After a new one, Microsoft gives everyone a new identity, and all of them have to
  connect their account again.
- **The address needs HTTPS.** Microsoft accepts `http://` only for `localhost`.

Microsoft's own help: [register an app](https://learn.microsoft.com/entra/identity-platform/quickstart-register-app),
[redirect address](https://learn.microsoft.com/entra/identity-platform/how-to-add-redirect-uri),
[secrets](https://learn.microsoft.com/entra/identity-platform/how-to-add-credentials),
[who may sign in](https://learn.microsoft.com/entra/identity-platform/howto-restrict-your-app-to-a-set-of-users).

### Zoho

You need a Zoho account in your organization. Use one that stays when somebody leaves.

**1. Find your data center.** Look at the address of Zoho when you are signed in. For `zoho.in` it is India, for
`zoho.eu` Europe, for `zoho.com` the United States. People whose accounts are in another data center cannot sign in.

**2. Add the client.** Go to the [Zoho API Console](https://api-console.zoho.com/). Choose *Get started*, or *Add
client* if you have one already. Then choose **Server-based Applications** and *Create now*.

- *Client Name*: `Niral`
- *Homepage URL*: the address of Niral, such as `https://reports.example.com`
- *Authorized Redirect URIs*: the redirect address from Niral
- Choose *Create*.

**3. Copy the client ID and the client secret.** Both are in the *Client Secret* tab.

**4. Enter them in Niral:**

| In Niral | From Zoho |
| --- | --- |
| *Client ID* | *Client Secret* tab |
| *Client secret* | *Client Secret* tab |
| *Data center* | the one from step 1 |
| *Your domains* | the domains of your email addresses, such as `example.com` |

- **Only confirmed email addresses at your domains** can sign in. Zoho does not tell Niral which organization somebody
  belongs to.
- **When somebody leaves, turn them off under** *People* **too.** They could keep a Zoho account with their old address.
- **If the client was registered in another data center,** open it in the API Console, choose the *Settings* tab and
  turn on yours. It can get a secret of its own there. Enter that one.

Zoho's own help: [register an app](https://www.zoho.com/accounts/protocol/oauth-setup.html),
[data centers](https://www.zoho.com/accounts/protocol/oauth/multi-dc.html).

### Turn it on and try it

Keep *Turned on* checked, and choose *Save*. Niral asks the provider whether it can be reached before it saves. Then
open Niral in a private window, and choose the new button on the sign-in page.

- **New people become viewers who see nothing yet.** Add them to a [group or folder](#people-groups-and-folders).
- **Check their username under** *People* before you do. It comes from the provider, and reports can use it to decide
  what somebody sees.
- **People who already have a password here** should connect the two *before* they use the new button: sign in with the
  password, choose their name in the menu, then *Connect*. Otherwise they get a second, empty account.
- **Another provider,** such as Okta or Keycloak, can be set up in `.env` with the `REPORTER_OIDC_` settings. The README
  explains them.

## Send reports by email

Schedules need a mail account. Until there is one, the clock next to reports is missing. Use an account of its own, such
as `reports@example.com`, and not that of a person. Only administrators can set it up.

Choose *Email* under *Manage*, and fill in:

| In Niral | Value |
| --- | --- |
| *Server* | see the table below |
| *Encryption* and *Port* | keep *STARTTLS* and 587 for Google and Zoho |
| *Username* | the address of the account, such as `reports@example.com` |
| *Password* | see the table below. Enter app passwords without spaces |
| *Sender* | the address of the account, with a name: `Reports <reports@example.com>` |
| *Allowed domains* | your own domains, such as `example.com` |

**Always fill in *Allowed domains*.** It lists where reports may be sent. Without it, designers can send reports to any
address in the world.

| Provider | Server | Password |
| --- | --- | --- |
| Google | `smtp.gmail.com` | an [app password](https://myaccount.google.com/apppasswords) of the account. It needs 2-Step Verification |
| Microsoft 365 | choose *Microsoft 365, without a password* | none. [See below](#microsoft-365-without-a-password) |
| Zoho Mail | `smtppro.zoho.com`, or `smtp.zoho.com` for free accounts | an app password, if the account uses two-factor authentication |

Choose *Save*. Niral connects to the mail server and signs in before it saves, and shows what is wrong if that fails. It
does not send anything. Changes count at once.

- **Coming from an older version:** the `REPORTER_SMTP_` and `REPORTER_MAIL_` settings in `.env` are not used any more.
  Enter them here, and delete them there. Until then schedules wait.
- **Mail providers limit how much an account can send in a day.** A schedule can send up to 500 copies at a time, so look
  at the limit of yours before people use lists.
- **To stop all schedules for a while,** turn off *Send reports by email*. What was due is sent once when you turn it on
  again.
- **A mail server with a certificate of your own authority** needs `REPORTER_SMTP_CA_FILE` in the environment of the
  server. The README explains it.
- **Google:** if the page for app passwords is not available, your organization or the settings of the account do not
  allow them.
- **Zoho:** outside the United States the address differs. The settings of the mail account show the right one under
  *Server Configurations Details*. App passwords are at Zoho Accounts under *Security*, *App passwords*.
- **Try it:** publish a small report, choose the clock next to it, and send it to yourself. *Schedules* shows why it
  failed if it did.

### Microsoft 365 without a password

**Microsoft is ending sending with a password,** step by step from the end of January 2027. Instead, an app that you register signs in
for Niral. If you still use a password, a Global or Exchange administrator can [exempt up to 50
mailboxes](https://aka.ms/SMTPBasicAuthDiag) until March 31, 2027. See [Microsoft's
announcement](https://techcommunity.microsoft.com/blog/exchange/reminder-smtp-auth-basic-authentication-will-be-disabled-by-default-soon/4583078).

You need a mailbox that sends, such as `reports@example.com`, an administrator who can agree to apps for everyone in Entra,
and an Exchange administrator.

**1. Register an app** as for [signing in](#microsoft), but without a redirect address, and make its secret. Use an app of its own,
so that the secret for sending cannot do anything else. Copy the **Application (client) ID**, the **Directory (tenant) ID** and
the **Value** of the secret.

**2. Allow it to send.** In the app, open *API permissions*, *Add a permission*, *APIs my organization uses*, and search for
*Office 365 Exchange Online*. Choose *Application permissions*, then **SMTP.SendAsApp**. Then choose *Grant admin
consent*.

**3. Copy the object ID.** Go to *Entra ID*, *Enterprise apps*, and open the app there. Copy its **Object ID**. *App registrations* shows
another one, which does not work.

**4. Give it the mailbox.** An Exchange administrator runs this in PowerShell, with your IDs and the address of your mailbox:

```powershell
Install-Module -Name ExchangeOnlineManagement
Connect-ExchangeOnline
New-ServicePrincipal -AppId "APPLICATION_ID" -ObjectId "OBJECT_ID" -DisplayName "Niral mail"
$app = Get-ServicePrincipal | Where-Object AppId -eq "APPLICATION_ID"
Add-MailboxPermission -Identity "reports@example.com" -User $app.Identity -AccessRights FullAccess
Set-CASMailbox -Identity "reports@example.com" -SmtpClientAuthenticationDisabled $false
```

The app can then use this mailbox and no other. It can also read it, so do not use the mailbox of a person.

**5. Enter them in Niral** under *Email*. Choose *Microsoft 365, without a password*, and enter the mailbox, both IDs and
the secret. The address of the *Sender* has to be the mailbox. Choose *Save*. Niral signs in before it saves.

| What Niral shows | What to do |
| --- | --- |
| *The client secret is wrong* | copy the *Value* of the secret, and not the *Secret ID* |
| *Microsoft knows the app but does not let it use this mailbox* | check steps 2 to 4, above all the object ID. New permissions can take a while to work |
| `5.7.139` | the mailbox does not allow *Authenticated SMTP*. See the last command. *Security defaults* also turn it off |
| `SendAsDenied` | the *Sender* has another address than the mailbox |

- **Security defaults have to be off,** because they turn off this way of sending for the whole organization. If you rely on them, replace
  them with Conditional Access first, or use another mail server.
- **The secret expires,** after two years at the latest. Then every schedule fails until you enter a new one. Put the date in your
  calendar.
- **A mailbox can send 30 messages in a minute and reach 10,000 people in a day.** Niral keeps to the first, so 500 copies take about
  18 minutes.
- **Only the worldwide Microsoft 365 works,** and not the separate ones for the government of the United States or in China.

Microsoft's own help: [apps that send](https://learn.microsoft.com/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth),
[turning on authenticated SMTP](https://learn.microsoft.com/exchange/clients-and-mobile-in-exchange-online/authenticated-client-smtp-submission),
[limits](https://learn.microsoft.com/office365/servicedescriptions/exchange-online-service-description/exchange-online-limits).

## Connect a database

**1. Make a login that can only read.** This is what really protects your data. Everyone who may use the connection can
see **everything this login can read**. In PostgreSQL, for example:

```sql
CREATE ROLE report_reader LOGIN PASSWORD '...';
GRANT CONNECT ON DATABASE sales TO report_reader;
GRANT USAGE ON SCHEMA public TO report_reader;
GRANT SELECT ON orders, customers TO report_reader;
```

The README has the same for MySQL, MariaDB and SQL Server. **On SQL Server these rights are the only thing that stops a
query from changing data.**

**2. Add it in Niral.** Open *Connections*, add the database, and test it. The password is stored encrypted.

**3. Choose who may use it,** with the *Who can use* icon next to the connection. Give it to designers, or to groups.
People who only run reports do not need it.

- **`localhost` does not work with Docker,** because there it means the container of Niral. Use the name of the database
  server.
- **The database server has to accept Niral.** Check its firewall when a test takes long and then fails.
- **Taking a connection away** stops new work with it. Published reports keep running.

## Turn on AI

Both parts are off at first. Choose *AI* under *Manage*. They are only for people who can design reports.

**Tools that connect to Niral.** *Let AI tools connect* lets people work on reports from Claude Code, Codex, Antigravity and
other tools that speak MCP. Each person signs in with the browser or makes a key under *AI tools*, and the tool can do what
that person can do. Turning it off stops all of them at once. On another computer than the server, this needs an
[address with HTTPS](#let-other-computers-in).

**The assistant in the designer** uses your organization's account at a provider, which charges for it.

| Provider | What you need |
| --- | --- |
| Anthropic | an API key from the [Claude Console](https://platform.claude.com) |
| Amazon Bedrock | a region where you may use the model, and a Bedrock API key, the access key of an AWS user, or credentials that the server already has, such as the role of its machine |
| OpenAI | an API key from the [OpenAI platform](https://platform.openai.com) |
| Google | a Gemini API key from [Google AI Studio](https://aistudio.google.com) |

1. Tick *Offer the assistant*, and choose the provider and the model. You can also type the name of another model.
2. Enter the key. It is stored encrypted, and never shown again.
3. Choose *Save*. Niral sends one very small request to try it, and saves only if that works.

These must be keys of an organization. People can use a personal subscription to Claude, ChatGPT or Gemini in their own
tools, with *Let AI tools connect*.

**To try it without a key,** Niral can use Claude Code on the server, with the sign-in and the plan of the person who runs it:

1. Install Claude Code on the server, and sign in with `claude`.
2. Put `REPORTER_CLAUDE_CODE=/home/me/.local/bin/claude` in `.env`, with the path that `which claude` shows, and restart Niral.
3. Choose *Claude Code on this server* as the provider. It then costs no extra, but counts towards the limits of the plan.

This is for your own use only: the assistant appears just for the administrator who turned it on, because Anthropic does
not allow sharing a personal plan. For everyone else, use a key. Claude Code also stores these conversations on the server, under
`~/.claude/projects`. It is not part of the Docker image.

**What leaves your network.** Messages and the report always go to the provider, including rows that are typed into it. With
*Let it see rows of data*, up to 20 rows of a dataset and the text on previewed pages go there too. Leave it off if they must
stay with you: the names of tables and columns are enough to build most reports. The same switch exists for AI tools.
Claude Opus 5.6 needs an account that lets Anthropic keep requests for 30 days.

With Docker, *the AWS credentials of this server* are those inside the container. Pass them on in `docker-compose.yml`, or
choose another way to sign in.

## People, groups and folders

| Role | For people who |
| --- | --- |
| *Viewer* | run reports |
| *Designer* | make reports. With *Can write database queries and scripts* also SQL and scripts |
| *Administrator* | set up everything, and see every folder |

1. **Add people** under *People*, or let them sign in once with Google, Microsoft or Zoho.
2. **Make designers** of those who make reports. Tick *Can write database queries and scripts* only for people
   you trust with it.
3. **Make groups** under *Groups* for people who need the same reports.
4. **Make a folder** with the plus sign next to *Folders*, and invite groups and people with *Who can use this folder*.

| Access to a folder | Allows |
| --- | --- |
| *Can run reports* | running published reports |
| *Can design reports* | also making, changing and scheduling them |
| *Can publish and invite* | also publishing and deleting them, and inviting others |

Give at least one designer in each folder *Can publish and invite*, or only administrators can publish there. How a
report shows each person only their own data is in the [user guide](user-guide.md#show-people-only-their-own-data).

**When somebody leaves,** open them under *People* and tick *Turned off*. That signs them out at once, and their
schedules stop sending. Blocking them only at Google, Microsoft or Zoho leaves them and their AI tools
signed in for up to 12 hours, or for longer if they also have a password, and their schedules go on.

## Backups

Three things belong together. Run this in the Niral folder regularly:

```sh
mkdir -p -m 700 ~/niral-backup
docker compose exec -T db pg_dump -U reporter reporter > ~/niral-backup/reporter.sql   # people, folders, reports, settings
docker compose exec -T app tar -C /data -cf - . > ~/niral-backup/data.tar              # uploaded files
cp .env ~/niral-backup/env                                                             # the keys
cp docker-compose.yml ~/niral-backup/                                                  # the version
```

The copies hold secrets. Keep them out of the Niral folder, store them like passwords, and move them to another computer.

**To bring everything back** on a new server, make a Niral folder with `docker-compose.yml` from the backup and `env` as
`.env`, and run `docker compose up -d`. Then run the commands below. On a server in use, they replace everything in the database.

```sh
docker compose exec -T app tar -C /data -xf - < ~/niral-backup/data.tar
docker compose stop app
docker compose exec db dropdb -U reporter reporter
docker compose exec db createdb -U reporter reporter
docker compose exec -T db psql -q -v ON_ERROR_STOP=1 -U reporter -d reporter < ~/niral-backup/reporter.sql
docker compose start app
```

## Update Niral

The bottom of this page shows the version that is running. The [release
notes](https://github.com/sambathselvaraj/niral/releases) say what is new.

1. Make a [backup](#backups).
2. Get the new `docker-compose.yml` in the Niral folder, as when [installing](#install-niral). If you changed yours, make the changes
   again.
3. Run `docker compose up -d`, and ask people to load the page again.

If you have a clone of the repository instead, check out the tag of the new version in step 2.

The database is changed for the new version when it starts. **The old version does not start with it any more,** so
going back means bringing the backup back too.

## When something goes wrong

`docker compose logs app` shows what the server says. Look there first.

| What you see | What to do |
| --- | --- |
| The server does not start | the last line of the log names the setting that is missing or wrong |
| *The request came from another site* | open Niral at exactly the address in `REPORTER_PUBLIC_URL` |
| Google: `redirect_uri_mismatch` | the redirect address at Google differs. Copy it again from *Sign-in*, and wait a little |
| Google: `org_internal` | the account does not belong to your organization |
| Microsoft: `AADSTS50011` | the redirect address at Microsoft differs, or is not of the kind *Web* |
| *… cannot be reached with these settings* | check the tenant ID, and whether the server can reach the internet |
| *The sign-in could not be confirmed* | often a wrong or expired client secret. The log has the reason |
| *This account does not belong to your organization* | its domain is missing under *Your domains* |
| *Your username is already in use here* | the person has an account already. They sign in as before, then choose *Connect* |
| *This sign-in already opens another account here* | open the empty account under *People*, choose *Remove single sign-on*, set any password and turn it off. Then *Connect* works |
| *Needs its secret again* under *Sign-in* | `REPORTER_SECRET_KEY` was changed. Bring the old one back, or enter the secrets again |
| *AI* says that its key is needed again | `REPORTER_SECRET_KEY` was changed. Bring the old one back, or enter the key again |
| An AI tool does not get to the sign-in page | it must use the address under *AI*, which begins with `REPORTER_PUBLIC_URL`. A proxy must pass on `/mcp`, `/oauth` and `/.well-known` |
| No clock next to published reports | [email](#send-reports-by-email) is not set up |
| A schedule fails | *Schedules* shows the reason. After five failures in a row it is paused |
| Nobody knows an administrator's password | make another one with `create-admin` and a new username |

## More settings

These are in `.env` too. The README lists all of them.

| Setting | Usual value | Meaning |
| --- | --- | --- |
| `REPORTER_WORKERS` | `2` | reports made at the same time. More need more memory |
| `REPORTER_RUN_TIMEOUT_SECONDS` | `120` | longest time for one report |
| `REPORTER_KEEP_OUTPUT_HOURS` | `24` | how long finished reports can be downloaded |
| `REPORTER_MAX_ROWS` | `100000` | most rows in one dataset |
