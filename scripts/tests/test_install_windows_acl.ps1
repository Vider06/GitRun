[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$SourcePath)
$ErrorActionPreference = 'Stop'
$source = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $SourcePath).Path)
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput($source, [ref]$tokens, [ref]$errors)
if ($errors.Count -gt 0) { throw 'Windows installer has PowerShell parse errors.' }

$directoryFunction = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'Set-RestrictedFileSystemAcl'
}, $true)
$fileFunction = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'New-RestrictedFileSystemSecurity'
}, $true)
if ($null -eq $directoryFunction -or $null -eq $fileFunction) {
    throw 'Restricted directory/file ACL helpers were not found.'
}
$directoryBody = $directoryFunction.Extent.Text
foreach ($required in @(
    'SetAccessRuleProtection($true, $false)',
    'RemoveAccessRuleSpecific($rule)',
    '$identity.User',
    'S-1-5-18',
    'S-1-5-32-544',
    'Set-Acl -LiteralPath $Path -AclObject $acl',
    'AreAccessRulesProtected'
)) {
    if (-not $directoryBody.Contains($required)) { throw "Restricted directory ACL helper is missing: $required" }
}
$fileBody = $fileFunction.Extent.Text
foreach ($required in @(
    'New-Object System.Security.AccessControl.FileSecurity',
    'SetAccessRuleProtection($true, $false)',
    '$identity.User',
    'S-1-5-18',
    'S-1-5-32-544'
)) {
    if (-not $fileBody.Contains($required)) { throw "Atomic file security descriptor is missing: $required" }
}

$securityAt = $source.IndexOf('$tempSecurity = New-RestrictedFileSystemSecurity')
$createAt = $source.IndexOf('[System.IO.FileStream]::new(')
$writeAt = $source.IndexOf('$writer.WriteLine($line)')
$moveAt = $source.IndexOf('Move-Item -LiteralPath $tempEnv -Destination $EnvFile -Force')
if ($securityAt -lt 0 -or $createAt -lt $securityAt -or $writeAt -lt $createAt -or $moveAt -lt $writeAt) {
    throw 'Credential temp file must be created with its protected DACL before token bytes are written and moved.'
}
if ($source.Contains('icacls $EnvFile')) { throw 'Credential file ACL is still being applied only after token writing.' }
Write-Output 'Windows installer ACL regression checks passed (explicit ACE removal and atomic pre-write credential protection).'

