#!/bin/sh
# Roda uma vez, pelo dono do projeto: cria a chave que assina o repositório apt,
# guarda-a nos segredos do GitHub e liga o GitHub Pages. Precisa do `gh` autenticado.
set -eu
repo=${1:-joaodobread/requester}
backup=${2:-$HOME/requester-apt-key.asc}
umask 077
if [ ! -e "$backup" ]; then
    GNUPGHOME=$(mktemp -d)
    export GNUPGHOME
    trap 'gpgconf --kill all; rm -rf "$GNUPGHOME"' EXIT
    gpg --batch --quiet --passphrase '' --quick-generate-key "Requester APT repository" ed25519 sign never
    gpg --batch --armor --export-secret-keys > "$backup"
fi
gh secret set APT_GPG_PRIVATE_KEY --repo "$repo" < "$backup"
gh api --silent -X POST "repos/$repo/pages" -f build_type=workflow 2>/dev/null ||
    gh api --silent -X PUT "repos/$repo/pages" -f build_type=workflow
# Por padrão o Pages só aceita publicar da branch principal; aqui quem publica são as tags.
gh api --silent -X PUT "repos/$repo/environments/github-pages" \
    -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true'
gh api --silent -X POST "repos/$repo/environments/github-pages/deployment-branch-policies" -f name='v*' -f type=tag 2>/dev/null || true
echo "Pronto. Guarde uma cópia segura de $backup: sem ela, quem já instalou teria de trocar a chave."
