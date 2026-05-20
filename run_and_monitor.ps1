# Run cargo and capture output
$process = Start-Process -FilePath "cargo" -ArgumentList "run", "--release" -WorkingDirectory "C:\bt-km" -NoNewWindow -PassThru -RedirectStandardOutput "output.log" -RedirectStandardError "error.log"

# Wait for 15 seconds
Start-Sleep -Seconds 15

# Check if process is still running
if ($process.HasExited -eq $false) {
    # Still running, show last 50 lines of output
    Write-Host "Process still running. Last 50 lines of output:"
    Get-Content "output.log" | Select-Object -Last 50
    Write-Host "`nError output:"
    Get-Content "error.log" | Select-Object -Last 20
    
    # Kill the process
    Stop-Process -InputObject $process -Force
} else {
    Write-Host "Process exited with code: $($process.ExitCode)"
    Write-Host "Full output:"
    Get-Content "output.log"
    Write-Host "`nError output:"
    Get-Content "error.log"
}
