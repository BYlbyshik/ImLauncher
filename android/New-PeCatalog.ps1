# Build a private version index from your own local standalone APKs. Makes no network calls.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Folder,
    [Parameter(Mandatory)][uri]$BaseUrl,
    [string]$BuildTools = "$env:LOCALAPPDATA\Android\Sdk\build-tools\36.1.0"
)
$ErrorActionPreference='Stop'
if ($BaseUrl.Scheme -ne 'https' -or $BaseUrl.UserInfo -or $BaseUrl.Fragment -or $BaseUrl.Query -or
    -not $BaseUrl.AbsoluteUri.EndsWith('/')) { throw 'Use an HTTPS folder URL ending with a slash.' }
$tools=(Resolve-Path -LiteralPath $BuildTools).ProviderPath
$folderPath=(Resolve-Path -LiteralPath $Folder).ProviderPath
Push-Location -LiteralPath $folderPath
try {
    $items=@(Get-ChildItem -LiteralPath $folderPath -Filter '*.apk' -File | Sort-Object Name)
    if ($items.Count -lt 1 -or $items.Count -gt 1024) {throw 'Expected 1 to 1024 standalone APK files.'}
    $seen=@{}
    $entries=@(foreach($apk in $items) {
        if ($apk.Length -eq 0 -or $apk.Length -gt 2GB -or $apk.Name -match '[^\x20-\x7E]') {throw "Check size or use an ASCII file name for aapt: $($apk.Name)"}
        $relative=".\$($apk.Name)"
        $badging=& "$tools\aapt.exe" dump badging $relative
        if($LASTEXITCODE -ne 0 -or !$badging) { throw "Cannot inspect $relative" }
        $head=($badging | Select-Object -First 1)
        if($head -notmatch "package: name='(com\.mojang\.(?:minecraftpe|minecraftpreview))'.*versionName='([0-9]{1,5}(?:\.[0-9]{1,5}){1,4})'") {
            throw "Not a supported package: $relative"
        }
        $pkg=$Matches[1];$version=$Matches[2]
        & java.exe -jar "$tools\lib\apksigner.jar" verify $relative
        if($LASTEXITCODE -ne 0){throw "Invalid APK signature: $relative"}
        $hash=(Get-FileHash -LiteralPath $apk.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($seen[$hash]) {throw "Duplicate APK: $relative"}
        $seen[$hash]=$true
        [ordered]@{
            version=$version; package=$pkg; size=$apk.Length; sha256=$hash
            url=$BaseUrl.AbsoluteUri+[uri]::EscapeDataString($apk.Name)
        }
    })
    $json=[ordered]@{format=1;versions=$entries} | ConvertTo-Json -Depth 4
    if([Text.Encoding]::UTF8.GetByteCount($json) -gt 1MB) {throw 'Index exceeds 1 MiB.'}
    $out=Join-Path $folderPath 'versions.json'
    if(Test-Path -LiteralPath $out){$out=Join-Path $folderPath ('versions-'+[Guid]::NewGuid().ToString('N')+'.json')}
    [IO.File]::WriteAllText($out,$json,[Text.UTF8Encoding]::new($false))
    Write-Output $out
} finally {Pop-Location}
