class Fes2 < Formula
  desc "Git-native typed Markdown memory and multi-agent coordination engine"
  homepage "https://github.com/markramm/fes2"
  license any_of: ["MIT", "Apache-2.0"]
  # Tagged release `url` and `sha256` will be populated on the v0.1.0 release cut.
  head "https://github.com/markramm/fes2.git", branch: "main"

  depends_on "rust" => :build

  def install
    # Pass --no-default-features if building in a network-isolated sandbox without ONNX download.
    system "cargo", "install", *std_cargo_args(path: "crates/fes2-surfaces")
  end

  test do
    assert_match "fes2", shell_output("#{bin}/fes --version")
    assert_match "fes2", shell_output("#{bin}/fes2 --version")
  end
end
