// Test-only pi extension: points built-in providers at the fake upstream.
export default function (pi) {
  for (const provider of ["anthropic", "openrouter"]) {
    pi.registerProvider(provider, { baseUrl: process.env.MU_FAKE_UPSTREAM, apiKey: "k" });
  }
}
