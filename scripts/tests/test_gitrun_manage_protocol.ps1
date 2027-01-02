[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$SourcePath)
$ErrorActionPreference = 'Stop'
$tokens = $null
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path -LiteralPath $SourcePath).Path, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count -gt 0) { throw 'Source PowerShell file has parse errors.' }
$functionAst = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Read-ProtocolLine'
    }, $true)
if ($null -eq $functionAst) { throw 'Read-ProtocolLine function was not found.' }
. ([scriptblock]::Create($functionAst.Extent.Text))

function New-ConnectedStreams {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $client = $null
    $server = $null
    try {
        $endpoint = [System.Net.IPEndPoint]$listener.LocalEndpoint
        $client = [System.Net.Sockets.TcpClient]::new()
        $connect = $client.ConnectAsync([System.Net.IPAddress]::Loopback, $endpoint.Port)
        # Observe connection failure before blocking on the listener. If the
        # connect task faults, AcceptTcpClient would otherwise wait forever.
        $connect.GetAwaiter().GetResult()
        $server = $listener.AcceptTcpClient()
        return @{
            Client       = $client
            Server       = $server
            ClientStream = $client.GetStream()
            ServerStream = $server.GetStream()
        }
    }
    catch {
        if ($server) { $server.Close() }
        if ($client) { $client.Close() }
        throw
    }
    finally {
        $listener.Stop()
    }
}
function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

$pair = New-ConnectedStreams
try {
    $pair.ClientStream.Write([byte[]](13, 13, 13, 13), 0, 4)
    $pair.ClientStream.Flush()
    $threw = $false
    try { [void](Read-ProtocolLine -Stream $pair.ServerStream -MaxBytes 3) }
    catch { $threw = $_.Exception.Message -like '*too long*' }
    Assert-True $threw 'Carriage returns were not included in the protocol byte limit.'
}
finally { $pair.Client.Close(); $pair.Server.Close() }

Add-Type -TypeDefinition @'
using System.Net.Sockets;
using System.Threading;
public static class GitRunProtocolTestSender {
    public static Thread Start(NetworkStream stream) {
        var thread = new Thread(() => {
            foreach (byte value in new byte[] { 71, 73, 84, 10 }) {
                Thread.Sleep(250);
                try { byte[] payload = new byte[] { value }; stream.Write(payload, 0, payload.Length); stream.Flush(); }
                catch { return; }
            }
        });
        thread.IsBackground = true;
        thread.Start();
        return thread;
    }
}
'@

$pair = New-ConnectedStreams
$sender = [GitRunProtocolTestSender]::Start($pair.ClientStream)
try {
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $threw = $false
    try { [void](Read-ProtocolLine -Stream $pair.ServerStream -MaxBytes 512 -DeadlineMilliseconds 600) }
    catch { $threw = $_.Exception.Message -like '*deadline exceeded*' -or $_.Exception -is [System.IO.IOException] }
    $clock.Stop()
    Assert-True $threw 'A slow-drip greeting did not time out.'
    Assert-True ($clock.ElapsedMilliseconds -lt 1800) 'The greeting exceeded its absolute deadline by too much.'
}
finally {
    $pair.Client.Close()
    $pair.Server.Close()
    try { [void]$sender.Join(1000) } catch {}
}

$pair = New-ConnectedStreams
try {
    $payload = [System.Text.Encoding]::ASCII.GetBytes(('GITRUN' + [char]13 + [char]10))
    $pair.ClientStream.Write($payload, 0, $payload.Length)
    $pair.ClientStream.Flush()
    $actual = Read-ProtocolLine -Stream $pair.ServerStream -MaxBytes 16 -DeadlineMilliseconds 1000
    Assert-True ($actual -ceq 'GITRUN') 'A valid CRLF protocol line did not parse correctly.'
}
finally { $pair.Client.Close(); $pair.Server.Close() }

# The management wrapper must fail closed if OpenSSH cannot establish its reverse forward.
$sourceText = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $SourcePath).Path)
if ($sourceText -notmatch [regex]::Escape("'ExitOnForwardFailure=yes'")) {
    throw 'The SSH wrapper does not require successful reverse-forward establishment.'
}
if ($sourceText -match [regex]::Escape("'ExitOnForwardFailure=no'")) {
    throw 'The SSH wrapper still permits startup after reverse-forward failure.'
}
if ($sourceText -notmatch 'SSH management session failed with exit code') {
    throw 'The SSH wrapper does not abort when the forwarding session exits unsuccessfully.'
}
$cleanupMarker = '# The remote EXIT trap handles normal sessions.'
$cleanupStart = $sourceText.IndexOf($cleanupMarker, [System.StringComparison]::Ordinal)
if ($cleanupStart -lt 0) {
    throw 'The SSH wrapper has no explicit startup-failure cleanup section.'
}
$cleanupSection = $sourceText.Substring($cleanupStart)
if ($cleanupSection -notmatch '\$cleanupInfo\.Arguments = .*?rm -f -- \{0\}') {
    throw 'The SSH wrapper does not clean up the private token file after startup failure.'
}
if ($sourceText -match 'sleep 600;\s*rm -f --') {
    throw 'The token file is still deleted by an elapsed-time timer before first use.'
}

Write-Output 'GitRun PowerShell protocol regression tests passed (byte cap, absolute deadline, CRLF).'
