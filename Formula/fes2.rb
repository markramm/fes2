class Fes2 < Formula
  desc "Git-native typed Markdown memory and multi-agent coordination engine"
  homepage "https://github.com/markramm/fes2"
  license any_of: ["MIT", "Apache-2.0"]
  # Release cut: `scripts/render-homebrew-formula.py --tag v0.1.0 --sums SHA256SUMS.txt > Formula/fes2.rb`
  # rewrites this file to install the prebuilt release binaries (no Rust toolchain needed) and keeps
  # `--HEAD` building from source. Until then, `brew install --HEAD fes2` compiles from source.
  head "https://github.com/markramm/fes2.git", branch: "main"

  depends_on "rust" => :build

  def install
    # Pass --no-default-features if building in a network-isolated sandbox without ONNX download.
    args = std_cargo_args(path: "crates/fes2-surfaces")
    args << "--no-default-features" if OS.mac? && Hardware::CPU.intel?
    system "cargo", "install", *args
  end

  test do
    assert_match "fes2", shell_output("#{bin}/fes --version")
    assert_match "fes2", shell_output("#{bin}/fes2 --version")
  end
end
