<#
.SYNOPSIS
  Crée le certificat auto-signé de signature de code de WinBackup (à faire une seule fois).

.DESCRIPTION
  Produit dans le dossier choisi (hors du dépôt) :
    - WinBackup-signing.pfx      clé privée + certificat, protégés par mot de passe (à garder secret)
    - WinBackup-signing.cer      certificat public (à distribuer aux postes qui doivent faire confiance à l'exe)
    - WinBackup-signing.pfx.b64  le .pfx en base64, à coller dans le secret GitHub SIGN_CERT_PFX

  Ensuite, dans GitHub (Settings > Secrets and variables > Actions) :
    SIGN_CERT_PFX       contenu de WinBackup-signing.pfx.b64
    SIGN_CERT_PASSWORD  le mot de passe saisi ici

  La CI signe alors chaque exe et joint le certificat public (.cer) à la release.
  Le certificat est retiré du magasin Windows après l'export : seuls les fichiers restent.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\new-signing-cert.ps1 -OutDir "$env:USERPROFILE\WinBackup-cert"
#>
param(
    [Parameter(Mandatory)] [string] $OutDir,
    [string] $Subject = "CN=WinBackup (auto-signé), O=aubierr, L=GitHub aubierr/Winbackup-Rust",
    [int] $Years = 5,
    # Mot de passe aléatoire écrit dans WinBackup-signing.password.txt (au lieu de le saisir)
    [switch] $GeneratePassword
)
$ErrorActionPreference = "Stop"

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$pfx = Join-Path $OutDir "WinBackup-signing.pfx"
$cer = Join-Path $OutDir "WinBackup-signing.cer"
if (Test-Path $pfx) { throw "$pfx existe déjà : supprimez-le d'abord si vous voulez vraiment un nouveau certificat." }

if ($GeneratePassword) {
    $bytes = New-Object byte[] 24
    [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $plain = [Convert]::ToBase64String($bytes)
    [IO.File]::WriteAllText((Join-Path $OutDir "WinBackup-signing.password.txt"), $plain)
    $password = ConvertTo-SecureString $plain -AsPlainText -Force
    Remove-Variable plain
} else {
    $password = Read-Host -AsSecureString "Mot de passe du .pfx"
}

$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $Subject `
    -KeyAlgorithm RSA -KeyLength 3072 -HashAlgorithm SHA256 `
    -KeyExportPolicy Exportable -CertStoreLocation Cert:\CurrentUser\My `
    -NotAfter (Get-Date).AddYears($Years)
try {
    Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $password | Out-Null
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    [IO.File]::WriteAllText("$pfx.b64", [Convert]::ToBase64String([IO.File]::ReadAllBytes($pfx)))
} finally {
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)"
}

$sha256 = (Get-FileHash $cer -Algorithm SHA256).Hash
Write-Host ""
Write-Host "Certificat créé, valable jusqu'au $($cert.NotAfter.ToString('dd/MM/yyyy'))"
Write-Host "  Empreinte SHA1   : $($cert.Thumbprint)"
Write-Host "  SHA256 du .cer   : $sha256"
Write-Host ""
Write-Host "À faire :"
Write-Host "  1. Secret GitHub SIGN_CERT_PFX      = contenu de $pfx.b64"
if ($GeneratePassword) {
    Write-Host "  2. Secret GitHub SIGN_CERT_PASSWORD = contenu de $(Join-Path $OutDir 'WinBackup-signing.password.txt')"
    Write-Host "  3. Supprimer $pfx.b64 une fois les secrets enregistrés ; garder $pfx et le mot de passe en lieu sûr."
} else {
    Write-Host "  2. Secret GitHub SIGN_CERT_PASSWORD = le mot de passe saisi"
    Write-Host "  3. Supprimer $pfx.b64 une fois le secret enregistré ; garder $pfx en lieu sûr."
}
