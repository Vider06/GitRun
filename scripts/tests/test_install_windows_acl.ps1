[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$SourcePath)
$ErrorActionPreference = 'Stop'
$source = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $SourcePath).Path)
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput($source, [ref]$tokens, [ref]$errors)
if ($errors.Count -gt 0) { throw 'Windows installer has PowerShell parse errors.' }

$function = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'Set-RestrictedFileSystemAcl'
}, $true)
if ($null -eq $function) { throw 'Restricted ACL helper was not found.' }
$body = $function.Extent.Text
foreach ($required in @(
    'SetAccessRuleProtection($true, $false)',
    'RemoveAccessRuleSpecific($rule)',
    'GetCurrent().User',
    'S-1-5-18',
    'S-1-5-32-544',
    'Set-Acl -LiteralPath $Path -AclObject $acl',
    'AreAccessRulesProtected'
)) {
    if (-not $body.Contains($required)) { throw "Restricted ACL helper is missing: $required" }
}
if ($body -match 'icacls') { throw 'Restricted ACL helper must not preserve unknown explicit ACEs through icacls grant replacement.' }

$writeAt = $source.IndexOf('[System.IO.File]::WriteAllLines($tempEnv')
$secureAt = $source.IndexOf('Set-RestrictedFileSystemAcl -Path $tempEnv')
$createAt = $source.IndexOf('[System.IO.File]::Open(')
if ($createAt -lt 0 -or $secureAt -lt $createAt -or $writeAt -lt $secureAt) {
    throw 'Credential temp file must be created empty, secured, and only then populated.'
}
$moveAt = $source.IndexOf('Move-Item -LiteralPath $tempEnv -Destination $EnvFile -Force')
if ($moveAt -lt $writeAt) { throw 'Credential file replacement occurs before the protected file is populated.' }
if ($source.Contains('icacls $EnvFile')) { throw 'Credential file ACL is still being applied only after token writing.' }
Write-Output 'Windows installer ACL regression checks passed (explicit ACE removal and pre-write credential protection).'
