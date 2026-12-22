class Fes2 < Formula
  desc "Git-native typed Markdown memory and multi-agent coordination engine"
  homepage "https://github.com/markramm/fes2"
  version "0.1.0"
  license any_of: ["MIT", "Apache-2.0"]
  head "https://github.com/markramm/fes2.git", branch: "main"

  on_macos do
    on_arm do
      url "https://github.com/markramm/fes2/releases/download/v0.1.0/fes2-v0.1.0-aarch64-apple-darwin-semantic.tar.gz"
      sha256 "3a4499f88922ccfeab08462d554e782050e707112e1564ec5f70216b81bbc5a7"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/markramm/fes2/releases/download/v0.1.0/fes2-v0.1.0-aarch64-unknown-linux-gnu-semantic.tar.gz"
      sha256 "471639b789fc621f38c34d1b7151f7b0358ad52ce724d94006dcd164d8f525ca"
    end
    on_intel do
      url "https://github.com/markramm/fes2/releases/download/v0.1.0/fes2-v0.1.0-x86_64-unknown-linux-gnu-semantic.tar.gz"
      sha256 "4f8b01ad2f9327f1df8cac6ff46146d4b80c6c7d9f0ee2a41ee5e68e0e9c6cf3"
    end
  end

  head do
    depends_on "rust" => :build
  end

  def install
    if build.head?
      args = std_cargo_args(path: "crates/fes2-surfaces")
      args << "--no-default-features" if OS.mac? && Hardware::CPU.intel?
      system "cargo", "install", *args
    else
      bin.install "fes"
      bin.install_symlink "fes" => "fes2"
    end
  end

  test do
    assert_match "fes ", shell_output("#{bin}/fes --version")
    assert_match "fes2 ", shell_output("#{bin}/fes2 --version")
  end
end
