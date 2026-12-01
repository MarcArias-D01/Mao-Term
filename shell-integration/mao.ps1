# Mao-Term shell integration for Windows PowerShell 5.1 and PowerShell 7+.
# Emits OSC 133 (prompt / command marks) and OSC 7 (current directory),
# and defines `mao open <file>` (OSC 7770) to show a file in Mao-Term's viewer.
# See docs/specs/shell-integration.md. Loaded automatically by Mao-Term; safe to load twice.

if ($global:__MaoTerm) { return }
$global:__MaoTerm = @{ Prompt = $function:prompt; Ran = $false }

function global:prompt {
    # Must be the first statement: status of the last command.
    $ok = $?
    $code = $global:LASTEXITCODE
    $e = [char]27
    $bel = [char]7
    $sb = [System.Text.StringBuilder]::new()

    if ($global:__MaoTerm.Ran) {
        $exit = if ($ok) { 0 } elseif ($code) { $code } else { 1 }
        [void]$sb.Append("$e]133;D;$exit$bel")
    }
    $global:__MaoTerm.Ran = $true

    $loc = $executionContext.SessionState.Path.CurrentLocation
    if ($loc.Provider.Name -eq 'FileSystem') {
        $uri = ([System.Uri]::new($loc.ProviderPath)).AbsoluteUri
        [void]$sb.Append("$e]7;$uri$bel")
    }

    [void]$sb.Append("$e]133;A$bel")
    [void]$sb.Append((& $global:__MaoTerm.Prompt))
    [void]$sb.Append("$e]133;B$bel")

    # Don't let the prompt itself change the visible exit code.
    $global:LASTEXITCODE = $code
    return $sb.ToString()
}

# Mao's art (oni.ans / oni.txt, lines padded to one width) with `$Text` in a
# speech bubble beside his face. Non-ASCII characters are written as [char]
# codes: Windows PowerShell reads this file in the ANSI code page.
function global:__MaoOni([bool]$Ascii, [string]$Text) {
    $file = if ($Ascii) { 'oni.txt' } else { 'oni.ans' }
    $art = [IO.File]::ReadAllText((Join-Path $env:MAO_INTEGRATION_DIR $file), [Text.Encoding]::UTF8)
    if (-not $Text.Trim()) { return $art }

    $max = 40                                  # bubble text width
    $offset = if ($Ascii) { 7 } else { 8 }     # art row of the bubble's top
    $rows = $art.TrimEnd("`n").Split("`n")
    $maxLines = $rows.Count - $offset - 2

    # Word wrap; words longer than the bubble are cut.
    $lines = New-Object System.Collections.Generic.List[string]
    foreach ($para in ($Text -split "`r?`n")) {
        $cur = ''
        foreach ($w in ($para -split ' ')) {
            if (-not $w) { continue }
            while ($w.Length -gt $max) {
                if ($cur) { $lines.Add($cur); $cur = '' }
                $lines.Add($w.Substring(0, $max))
                $w = $w.Substring($max)
            }
            if (-not $cur) { $cur = $w }
            elseif ($cur.Length + 1 + $w.Length -le $max) { $cur += " $w" }
            else { $lines.Add($cur); $cur = $w }
        }
        $lines.Add($cur)
    }

    if ($Ascii) {
        $h = '-'; $v = '|'; $tl = '.'; $tr = '.'; $bl = "'"; $br = "'"; $tail = '<'; $ell = '...'
    } else {
        $h = [string][char]0x2500; $v = [string][char]0x2502
        $tl = [string][char]0x256D; $tr = [string][char]0x256E
        $bl = [string][char]0x2570; $br = [string][char]0x256F
        $tail = [string][char]0x25C0; $ell = [string][char]0x2026
    }
    if ($lines.Count -gt $maxLines) {
        $lines.RemoveRange($maxLines, $lines.Count - $maxLines)
        $last = $lines[$maxLines - 1]
        $lines[$maxLines - 1] = $last.Substring(0, [Math]::Min($last.Length, $max - $ell.Length)) + $ell
    }

    $width = ($lines | Measure-Object -Property Length -Maximum).Maximum
    $bar = $h * ($width + 2)
    $bubble = @(" $tl$bar$tr")
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $side = if ($i -eq 0) { $tail } else { $v }
        $bubble += " $side " + $lines[$i].PadRight($width) + " $v"
    }
    $bubble += " $bl$bar$br"

    $sb = New-Object System.Text.StringBuilder
    for ($i = 0; $i -lt $rows.Count; $i++) {
        [void]$sb.Append($rows[$i])
        $j = $i - $offset
        if ($j -ge 0 -and $j -lt $bubble.Count) { [void]$sb.Append($bubble[$j]) }
        [void]$sb.Append("`n")
    }
    $sb.ToString()
}

# `mao open <file>`: show a file in Mao-Term's document viewer.
# `mao oni [--ascii] [message]`: print Mao (half blocks in 24-bit color, or
# plain ASCII), saying the message in a speech bubble if there is one.
function global:mao {
    param(
        [Parameter(Position = 0)][string]$Command,
        [Parameter(Position = 1, ValueFromRemainingArguments = $true)][string[]]$Rest
    )
    if ($Command -eq 'oni') {
        $ascii = $Rest -and $Rest[0] -eq '--ascii'
        if ($ascii) { $Rest = @($Rest | Select-Object -Skip 1) }
        $art = __MaoOni $ascii ($Rest -join ' ')
        # Windows PowerShell writes in the OEM code page by default: switch to UTF-8 for the blocks.
        $prev = [Console]::OutputEncoding
        try {
            [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
            [Console]::Write($art)
        } finally {
            [Console]::OutputEncoding = $prev
        }
        return
    }
    $Path = if ($Rest) { $Rest[0] } else { $null }
    if ($Command -ne 'open' -or -not $Path) {
        Write-Host 'usage: mao open <file> | mao oni [--ascii] [message]'
        return
    }
    $full = (Resolve-Path -LiteralPath $Path -ErrorAction Stop).ProviderPath
    $uri = ([System.Uri]::new($full)).AbsoluteUri
    [Console]::Write("$([char]27)]7770;open;$uri$([char]7)")
}
