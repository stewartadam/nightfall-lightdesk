#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Configure Git to sign this checkout's commits through an HTTPS service.
# cloud-setup.sh runs this from the repository root on fresh and restored
# checkouts. Leave all five HTTP_SSH_SIGNER_* variables unset to keep the
# current Git settings. A partial configuration stops setup.
#
# Configure these in Codex Cloud as described in CONTRIBUTING.md.
#   HTTP_SSH_SIGNER_NAME        Git author and committer name
#   HTTP_SSH_SIGNER_EMAIL       Verified email for the signing account
#   HTTP_SSH_SIGNER_PUBLIC_KEY  Ed25519 public key from a trusted source
#   HTTP_SSH_SIGNER_URL         https://<host>/v1/sign
#   HTTP_SSH_SIGNER_TOKEN       Network secret scoped to that exact host
#
# At commit time the client posts the SHA-512 digest with bearer authentication.
# The service keeps the private key and returns an armored SSH signature in
# the "git" namespace. The client verifies it against the pinned key before
# handing it to Git. Setup never writes the URL or token to disk.
set -euo pipefail

if [[ -z ${HTTP_SSH_SIGNER_URL:-} && -z ${HTTP_SSH_SIGNER_TOKEN:-} &&
      -z ${HTTP_SSH_SIGNER_PUBLIC_KEY:-} && -z ${HTTP_SSH_SIGNER_NAME:-} &&
      -z ${HTTP_SSH_SIGNER_EMAIL:-} ]]; then
  exit 0
fi

: "${HTTP_SSH_SIGNER_URL:?Set the HTTPS signing endpoint}"
: "${HTTP_SSH_SIGNER_TOKEN:?Configure the network secret for the signing host}"
: "${HTTP_SSH_SIGNER_PUBLIC_KEY:?Pin the signer Ed25519 public key}"
: "${HTTP_SSH_SIGNER_NAME:?Set the Git author name}"
: "${HTTP_SSH_SIGNER_EMAIL:?Set the verified Git email}"

fail() {
  echo "Cannot configure HTTP signing: $1" >&2
  exit 1
}

[[ $HTTP_SSH_SIGNER_URL =~ ^https://[a-zA-Z0-9.-]+(:[0-9]+)?/v1/sign$ ]] || fail 'expected https://host/v1/sign'

name=$HTTP_SSH_SIGNER_NAME
email=$HTTP_SSH_SIGNER_EMAIL
[[ $name != *[[:cntrl:]\<\>]* ]] || fail 'invalid author name'

# An allowed-signers principal must be a single literal, never a pattern.
[[ $email =~ ^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+$ ]] || fail 'invalid email'

# Discard the optional key comment before writing the allowed-signers entry.
[[ $HTTP_SSH_SIGNER_PUBLIC_KEY =~ ^ssh-ed25519[[:blank:]]+([A-Za-z0-9+/=]+)([[:blank:]][^[:cntrl:]]*)?$ ]] || fail 'invalid Ed25519 public key'
key="ssh-ed25519 ${BASH_REMATCH[1]}"

# Check environment overrides before changing any repository settings.
for var in GIT_AUTHOR_IDENT GIT_COMMITTER_IDENT; do
  identity=$(git -c user.name="$name" -c user.email="$email" var "$var")
  [[ $identity == "$name <$email> "* ]] || fail "$var overrides the signing identity"
done

# Stage the public key and verification policy outside the tracked tree.
umask 077
dir="$(git rev-parse --absolute-git-dir)/http-ssh-signing"
mkdir -p "$dir"
stage=$(mktemp -d "$dir/.setup.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT

printf '%s\n' "$key" > "$stage/key.pub"
ssh-keygen -lf "$stage/key.pub" >/dev/null || fail 'invalid public key'
printf '%s %s\n' "$email" "$key" > "$stage/allowed_signers"

# Check the cached client on every run. Verify downloads before installation.
revision=b12e7d8fb4d02c48077249c80f135e07abcdadc9
expected=ec2c96bfb09b37f1670d485145e4a685d8ddcf046925eb4e65721fef92424c6c
client="$dir/http-ssh-sign"

verified() {
  printf '%s  %s\n' "$expected" "$1" | sha256sum --check --status
}

if [[ ! -x $client ]] || ! verified "$client"; then
  curl -fsSL --proto '=https' --retry 2 --max-time 60 \
    "https://raw.githubusercontent.com/stewartadam/http-sshsig-signer/$revision/bin/http-ssh-sign" \
    -o "$stage/client"
  verified "$stage/client" || fail 'client checksum mismatch'
  chmod 700 "$stage/client"
  mv -f "$stage/client" "$client"
fi

mv -f "$stage/key.pub" "$dir/key.pub"
mv -f "$stage/allowed_signers" "$dir/allowed_signers"

# Limit the agent identity and automatic commit signing to this repository.
git config --local user.name "$name"
git config --local user.email "$email"
git config --local gpg.format ssh
git config --local gpg.ssh.program "$client"
git config --local user.signingkey "$dir/key.pub"
git config --local commit.gpgsign true

# Respect an existing trust policy, including one inherited from global config.
if ! git config --get gpg.ssh.allowedSignersFile >/dev/null; then
  git config --local gpg.ssh.allowedSignersFile "$dir/allowed_signers"
fi
