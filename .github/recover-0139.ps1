# One-shot recovery of an unpublished release from its original immutable source.
param(
    [Parameter(Mandatory)][string]$NotesPath,
    [Parameter(Mandatory)][string]$EvidencePath
)
$ErrorActionPreference = 'Stop'
$sourceRef = 'refs/tags/v0.13.9'
$sourceTagObject = '66246854deb924c60a206d411f2d037cbe650962'
$sourceCommit = 'a1aafd6e1f7b7d502c3c9dc38307a38d14d49b69'
$sourceTree = '7cb0b382a3e7dc663929c8420927cfb12a07a02f'
$notesCommit = 'b7f33a8edd0b6f25b8605eddf0a3b6400f2408fd'
$notesTree = '0cf96af06ae76190c70182e13be29eba79da7f8a'
$recoveryRef = 'refs/tags/v0.13.9-recovery'

function GitValue {
    $value = @(git @args)
    if ($LASTEXITCODE -ne 0 -or $value.Count -ne 1) { throw "Could not resolve git $args" }
    return $value[0].Trim()
}
function CheckRemoteTag([string]$ref, [string]$object, [string]$commit) {
    $lines = @(git ls-remote --tags origin $ref "$ref^{}")
    if ($LASTEXITCODE -ne 0 -or $lines.Count -ne 2) { throw "Cannot resolve annotated remote tag $ref" }
    $refs = @{}
    foreach ($line in $lines) {
        $parts = $line -split "\s+", 2
        if ($parts.Count -ne 2 -or $refs.ContainsKey($parts[1])) { throw "Malformed remote tag $ref" }
        $refs[$parts[1]] = $parts[0]
    }
    if ($refs[$ref] -ne $object -or $refs["$ref^{}"] -ne $commit) {
        throw "Immutable remote tag mismatch: $ref"
    }
}

if ($env:GITHUB_REPOSITORY -cne 'finnwasabi/rustysteel' -or
    $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or
    $env:GITHUB_REF -cne $recoveryRef -or
    $env:GITHUB_WORKFLOW_REF -cne 'finnwasabi/rustysteel/.github/workflows/recover-0139.yml@refs/tags/v0.13.9-recovery') { throw 'This recovery may run only on its exact repository and recovery tag' }
$workflowCommit = GitValue rev-parse HEAD
$workflowTree = GitValue rev-parse 'HEAD^{tree}'
if ($env:GITHUB_WORKFLOW_SHA -cne $workflowCommit) { throw 'Recovery workflow and checkout differ' }
$recoveryObject = GitValue rev-parse $recoveryRef
if ((GitValue cat-file -t $recoveryObject) -ne 'tag') { throw 'Recovery tag must be annotated' }
CheckRemoteTag $recoveryRef $recoveryObject $workflowCommit
CheckRemoteTag $sourceRef $sourceTagObject $sourceCommit
if ((GitValue rev-parse $sourceRef) -ne $sourceTagObject -or
    (GitValue rev-parse "$sourceRef^{}") -ne $sourceCommit -or
    (GitValue rev-parse "$sourceCommit^{tree}") -ne $sourceTree -or
    (GitValue rev-parse "$notesCommit^{tree}") -ne $notesTree) { throw 'Pinned source or notes identity mismatch' }

# The CI checkout and original runtime must differ only in these recovery-related files.
$allowed = @('CHANGELOG.md', '.github/workflows/ci.yml', '.github/workflows/release.yml',
    '.github/workflows/recover-0139.yml', '.github/recover-0139.ps1')
$changed = @(git diff --name-only --no-renames $sourceCommit $workflowCommit)
if ($LASTEXITCODE -ne 0 -or @($changed | Where-Object { $_ -cnotin $allowed }).Count -ne 0) {
    throw 'Recovery commit changed runtime files; stop'
}
git merge-base --is-ancestor $notesCommit $workflowCommit
if ($LASTEXITCODE -ne 0) { throw 'Notes commit must be an ancestor of recovery workflow' }
if ((GitValue rev-parse "${workflowCommit}:CHANGELOG.md") -ne (GitValue rev-parse "${notesCommit}:CHANGELOG.md")) {
    throw 'Recovery workflow changelog differs from the pinned notes'
}
$manifestSource = @(git show "${sourceCommit}:Cargo.toml")
if ($LASTEXITCODE -ne 0 -or @($manifestSource | Select-String '^version = "0\.13\.9"$').Count -ne 1) { throw 'Source version mismatch' }

# A failed query is not evidence that there is no release. Recheck before signing and publishing.
$releases = @(gh api 'repos/finnwasabi/rustysteel/releases?per_page=100' --paginate --jq '.[].tag_name')
if ($LASTEXITCODE -ne 0 -or -not $releases.Count) { throw 'Release lookup failed or unexpectedly empty' }
foreach ($tag in $releases) {
    if ($tag -eq 'v0.13.9') { throw 'Existing 0.13.9 release or draft' }
    if ($tag -match '^v(\d+\.\d+\.\d+)$' -and [version]$Matches[1] -gt [version]'0.13.9') {
        throw "A newer release exists: $tag"
    }
}
$entry = @(git show "${notesCommit}:CHANGELOG.md")
if ($LASTEXITCODE -ne 0) { throw 'Pinned changelog lookup failed' }
$log = $entry -join "`n"
$entries = [regex]::Matches($log, '(?ms)^## \[0\.13\.9\][^\n]*\n(.*?)(?=^## \[|\z)')
if ($entries.Count -ne 1 -or -not $entries[0].Groups[1].Value.Trim()) { throw 'Pinned notes lack exactly one nonempty 0.13.9 section' }
$m = $entries[0]
$notes = $m.Groups[1].Value.Trim() + "`n`n" +
    'Release recovery: this installer was rebuilt from the original immutable v0.13.9 tag. Release notes were recovered from the reviewed main commit; the signed RECOVERY-PROVENANCE.json identifies both source and recovery workflow.'
[IO.File]::WriteAllText($NotesPath, $notes, [Text.UTF8Encoding]::new($false))
$evidence = [ordered]@{
    schema = 'rustysteel-release-recovery/v1'
    repository = $env:GITHUB_REPOSITORY
    sourceRef = $sourceRef
    sourceTagObject = $sourceTagObject
    sourceCommit = $sourceCommit
    sourceTree = $sourceTree
    notesCommit = $notesCommit
    notesTree = $notesTree
    notesSha256 = (Get-FileHash -LiteralPath $NotesPath -Algorithm SHA256).Hash.ToLowerInvariant()
    workflowRef = $recoveryRef
    workflowTagObject = $recoveryObject
    workflowCommit = $workflowCommit
    workflowTree = $workflowTree
    workflow = '.github/workflows/recover-0139.yml'
    runId = $env:GITHUB_RUN_ID
    runAttempt = $env:GITHUB_RUN_ATTEMPT
}
$evidence | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $EvidencePath -Encoding utf8NoBOM
Write-Host "Verified immutable source $sourceRef at $sourceCommit, notes at $notesCommit, workflow at $workflowCommit"
