# Installing Tsukai

You need Docker with Compose, a Proton account with Drive, and, for the VPN, a paid Proton VPN plan. Another VPN works too, as long as [gluetun](https://github.com/qdm12/gluetun) supports it.

## 1. Files

```sh
git clone https://github.com/narrrl/tsukai && cd tsukai
docker build -t tsukai:latest .
cd deploy
mkdir -m 700 secrets
openssl rand -base64 32 > secrets/session_key
touch secrets/smtp_password secrets/wireguard_key
```

`session_key` opens the stored Proton session. Keep it out of backups of the data volume, or whoever finds the backup has both.

## 2. VPN key

On account.protonvpn.com, under Downloads, create a WireGuard configuration for Linux with **NAT-PMP (Port Forwarding)** turned on. Put the value after `PrivateKey =` into `secrets/wireguard_key`. The key is valid for a year; enter its end date under Settings to get a reminder.

## 3. Mail

Fill in the `[mail]` section of `tsukai.toml`, and put the password into `secrets/smtp_password`. Proton Mail offers SMTP tokens for addresses on your own domain: `smtp.protonmail.ch`, port 587. Leave the section out to send no mail.

The containers run as user 65532, which has to be able to read the two files it uses:

```sh
sudo chown 65532 secrets/session_key secrets/smtp_password
sudo chmod 400 secrets/*
```

## 4. Start

```sh
docker compose up -d
docker compose logs app | grep "Setup code"
```

Open http://127.0.0.1:8486, enter the code and choose a password. Then, under Settings:

1. Sign in to Proton.
2. Add your library folders. Each folder directly inside one is a series, or in a library for anything else, whatever you [put into it](watches.md).
3. Add the sources you want to search, by pasting the address of a site. None is set up for you.

Then open Library and choose *Follow your library*.

The interface listens on this machine only. To reach it from elsewhere, put it behind a VPN or a reverse proxy with HTTPS, and set `secure_cookie = true` for the latter. The proxy has to pass the `Host` header on unchanged.

With HTTPS, or on the machine itself, a browser can also install it as an app. Look for *Install* or *Add to home screen* in its menu.

## Checking the VPN

```sh
# The address the engine is seen under. It must not be your server's.
docker run --rm --network container:tsukai-vpn-1 curlimages/curl -s https://ipinfo.io/ip
```

Then stop the VPN with `docker compose stop vpn`. The interface reports that nothing is downloaded, and the engine has no other way out.

## Without a VPN

Set `allow_no_vpn = true` and remove `device` and `port_file` under `[engine]`, then run one container with `serve --embedded-engine`. Every peer sees your server's address.

## Backup

Tsukai copies its database once a day to `backups` in the `data` volume and keeps the last seven copies. They help against a mistake, not against a broken disk: download one now and then under Settings, or back up the `data` volume to another machine. To go back to a copy, stop the containers, put it in place of `tsukai.db`, delete `tsukai.db-wal` and `tsukai.db-shm`, and start them again.

`downloads` and `engine` can be lost: Tsukai downloads again what had not reached Drive.

## Forgotten password

```sh
docker compose run --rm app password
```
