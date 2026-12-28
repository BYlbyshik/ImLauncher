# Local SDK build for the beta channel. Keep the existing Android debug signature for upgrades.
param(
    [string]$Sdk = $(if($env:ANDROID_SDK_ROOT){$env:ANDROID_SDK_ROOT}elseif($env:ANDROID_HOME){$env:ANDROID_HOME}else{Join-Path $env:LOCALAPPDATA 'Android\Sdk'}),
    [string]$BuildTools = '36.1.0',
    [string]$Platform = 'android-28',
    [switch]$ResourcesOnly
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$bt = Join-Path $Sdk "build-tools\$BuildTools"
$android = Join-Path $Sdk "platforms\$Platform\android.jar"
if(!(Test-Path -LiteralPath $android)) { throw "Missing $android" }
Push-Location -LiteralPath $PSScriptRoot
try {
$src = Join-Path . 'app\src\main'
$build = Join-Path . 'build'
$dist = Join-Path . 'dist'
$apk = Join-Path $dist 'ImLauncher-Android-debug.apk'
$classes = Join-Path $build 'classes'
$generated = Join-Path $build 'generated'
$dex = Join-Path $build 'dex'
New-Item -ItemType Directory -Force $build,$dist,$classes,$generated,$dex | Out-Null
function Invoke-BuildTool([string]$Tool, [string[]]$Arguments) {
    & $Tool @Arguments
    if($LASTEXITCODE -ne 0){throw "$Tool exited with $LASTEXITCODE"}
}
Invoke-BuildTool "$bt\aapt2.exe" @('compile','--dir',"$src\res",'-o',"$build\resources.zip")
Invoke-BuildTool "$bt\aapt2.exe" @('link','-I',$android,'--manifest',"$src\AndroidManifest.xml",'--java',$generated,'-o',"$build\base.apk","$build\resources.zip")
if($ResourcesOnly){return}
$javaSources = @(Get-ChildItem -LiteralPath "$src\java",$generated -Filter '*.java' -Recurse -File | ForEach-Object {$_.FullName})
# Compile into a fresh directory to prevent removed classes from leaking into builds.
$classes = Join-Path $classes ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $classes | Out-Null
Invoke-BuildTool 'javac.exe' (@('-encoding','UTF-8','--release','8','-classpath',$android,'-d',$classes) + $javaSources)
Invoke-BuildTool 'jar.exe' @('cf',"$build\app.jar",'-C',$classes,'.')
Invoke-BuildTool 'java.exe' @('-cp',"$bt\lib\d8.jar",'com.android.tools.r8.D8','--min-api','26','--lib',$android,'--output',$dex,"$build\app.jar")
Invoke-BuildTool 'jar.exe' @('uf',"$build\base.apk",'-C',$dex,'classes.dex')
Invoke-BuildTool "$bt\zipalign.exe" @('-f','-p','4',"$build\base.apk","$build\aligned.apk")
$signer = "$bt\lib\apksigner.jar"
$key = Join-Path $env:USERPROFILE '.android\debug.keystore'
if(!(Test-Path -LiteralPath $key)){
    New-Item -ItemType Directory -Force (Split-Path -Parent $key) | Out-Null
    Invoke-BuildTool 'keytool.exe' @('-genkeypair','-keystore',$key,'-storepass','android','-keypass','android','-alias','androiddebugkey','-keyalg','RSA','-keysize','2048','-validity','10000','-dname','CN=Android Debug,O=Android,C=US')
}
Invoke-BuildTool 'java.exe' @('-jar',$signer,'sign','--ks',$key,'--ks-key-alias','androiddebugkey','--ks-pass','pass:android','--key-pass','pass:android','--v4-signing-enabled','false','--out',$apk,"$build\aligned.apk")
Invoke-BuildTool 'java.exe' @('-jar',$signer,'verify','--verbose',$apk)
Invoke-BuildTool "$bt\zipalign.exe" @('-c','-p','4',$apk)
$digest=(Get-FileHash -LiteralPath $apk).Hash.ToLowerInvariant()
"$digest  $([IO.Path]::GetFileName($apk))" | Set-Content -LiteralPath "$dist\SHA256SUMS.txt" -Encoding ascii
Get-FileHash -LiteralPath $apk | Format-List Path,Hash
} finally { Pop-Location }
