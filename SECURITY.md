# Security and privacy

This is research software for a trusted application and two machines you administer. The renderer accepts GPU work and runs native Vulkan and codec code. It is not designed for multi-tenant hosting or untrusted clients.

- Run as a regular user. Keep SSH host verification and OS code integrity enabled. Use a dedicated SSH alias without extra port forwards, shell hooks or agent forwarding. Verify the destination yourself before running a benchmark.
- The included launcher binds local sockets to loopback and creates a fresh token for each session. The token is passed to the Linux service over standard input. The ICD receives it through the launched process environment. The temporary manifest holds the library path only.
- Close other untrusted software on both machines. Processes running as the same user may be able to read environment variables. A process using the driver can send application memory and shaders to the renderer. The renderer can see both those bytes and the resulting images.
- Use only a trusted checkout, engine, PK3 files and locally built binaries. Do not expose the Vulkan socket to a LAN or the internet. Do not install the experimental DLL globally or weaken Windows policy to load it.
- Treat logs and traces as private. Share only redacted diagnostics and numeric summaries. Inspect the contents before posting. Do not attach application captures to issues.

For a security concern, use GitHub's private security reporting option if it is enabled. Otherwise open an issue requesting a private contact channel without including sensitive details or reproduction material. Ordinary bugs and performance reports can use the [issue template](ISSUE_TEMPLATE.md).
