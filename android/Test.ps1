param(
    [string]$JsonJar = "$env:ProgramFiles\Android\Android Studio\plugins\grazie\lib\org.json-json.jar"
)
$ErrorActionPreference = 'Stop'
if (!(Test-Path -LiteralPath $JsonJar -PathType Leaf)) { throw "Pass -JsonJar with the path to the org.json JAR." }
$JsonJar = (Resolve-Path -LiteralPath $JsonJar).Path
Push-Location -LiteralPath $PSScriptRoot
try {
    $out = 'build\unit-tests'
    $src = 'app\src\main\java\ru\imcraft\imlauncher'
    New-Item -ItemType Directory -Force $out | Out-Null
    javac.exe --release 8 -encoding UTF-8 -cp $JsonJar -d $out "$src\PackArchive.java" "$src\NicknameEdit.java" tests\PackArchiveTest.java tests\NicknameEditTest.java "$src\VersionIndex.java" tests\VersionIndexTest.java "$src\McpeHub.java" tests\McpeHubTest.java "$src\Download.java" tests\DownloadTest.java tests\HubTransferTest.java "$src\GitHubReleases.java" tests\GitHubReleasesTest.java
    if ($LASTEXITCODE) { throw 'Test compilation failed' }
    foreach ($test in @('PackArchiveTest','NicknameEditTest','VersionIndexTest','McpeHubTest','DownloadTest','HubTransferTest','GitHubReleasesTest')) {
        java.exe -cp "$out;$JsonJar" "ru.imcraft.imlauncher.$test"
        if ($LASTEXITCODE) { throw "$test failed" }
    }
} finally { Pop-Location }
