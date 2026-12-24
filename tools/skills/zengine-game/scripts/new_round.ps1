#requires -Version 7.3
param(
    [Parameter(Mandatory)][string]$Project,
    [string]$Cli = 'zengine'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandArgumentPassing = 'Standard'
$Project = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Project)
if (Test-Path -LiteralPath $Project) { throw "Choose a new project folder: $Project" }

function Invoke-RoundCommand {
    $result = & $Cli --json @args | ConvertFrom-Json
    if ($LASTEXITCODE -or !$result.ok) {
        throw "zengine $($args -join ' '): $($result.errors | ConvertTo-Json -Compress)"
    }
    foreach ($warning in $result.warnings) { Write-Warning $warning }
    return $result.data
}

function Set-RoundProperty($ObjectName, $Component, $Property, $Value) {
    Invoke-RoundCommand -p $Project scene component set $ObjectName $Component $Property $Value | Out-Null
}

Invoke-RoundCommand project new $Project --empty | Out-Null
# This keyboard-only demo has no mouse look and should leave the pointer free.
Invoke-RoundCommand -p $Project project settings set defaultCursorLocked false | Out-Null
Invoke-RoundCommand -p $Project project settings set defaultCursorVisible true | Out-Null
Copy-Item -LiteralPath "$PSScriptRoot/../assets/LandingRound.cs" -Destination "$Project/Assets/LandingRound.cs"
Invoke-RoundCommand -p $Project asset refresh | Out-Null
Invoke-RoundCommand -p $Project scripts compile --strict | Out-Null
$fields = (Invoke-RoundCommand -p $Project schema script LandingRound).schema.properties
if (!$fields.pad) { throw 'Missing LandingRound.pad field' }

# The empty project template already supplies the camera, light and meshes.
Invoke-RoundCommand -p $Project scene set-active Capsule false | Out-Null
foreach ($objectName in 'Ground', 'Cube', 'Sphere') {
    Set-RoundProperty $objectName MeshRenderer material 'builtin:Default'
}
Set-RoundProperty 'Main Camera' Camera fieldOfView 44
Set-RoundProperty Ground MeshRenderer tint '[0.08,0.15,0.25,1]'
Set-RoundProperty Cube Transform position '[1.2,0.1,0]'
Set-RoundProperty Cube Transform scale '[1.2,0.2,1.3]'
Set-RoundProperty Cube MeshRenderer tint '[0.05,0.95,0.7,1]'
Set-RoundProperty Sphere Transform position '[-2,0.7,0]'
Set-RoundProperty Sphere MeshRenderer tint '[1,0.45,0.05,1]'
Invoke-RoundCommand -p $Project scene component add Sphere UIDocument | Out-Null
Invoke-RoundCommand -p $Project scene component add Sphere LandingRound --props '{"pad":"@Cube"}' | Out-Null
$pad = Invoke-RoundCommand -p $Project scene get Cube
$round = Invoke-RoundCommand -p $Project scene get Sphere --component LandingRound
if ($round.component.props.fields.pad.'$ref' -ne $pad.id) { throw 'Incorrect pad reference' }
Invoke-RoundCommand -p $Project scene validate | Out-Null
Invoke-RoundCommand -p $Project project validate | Out-Null
Write-Output $Project
