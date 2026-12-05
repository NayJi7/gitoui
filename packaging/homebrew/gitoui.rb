# Homebrew formula for gitoui, served from the NayJi7/homebrew-tap repository:
#
#   brew install nayji7/tap/gitoui
#
# Installs the prebuilt release binaries (Linux uses the static musl builds).
# On every release, bump the version in the four URLs and the four sha256
# values from the release's checksum.txt.
class Gitoui < Formula
  desc "Terminal Git client with an image-rendered commit graph and GitHub PRs"
  homepage "https://gitoui.nayji7.dev/"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.1/gitoui-0.5.1-aarch64-apple-darwin.tar.gz"
      sha256 "b04d73634a8535e8682a95f22eff2a01d1aa56d34bd3d9c0b9c562b5193e7a70"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.1/gitoui-0.5.1-x86_64-apple-darwin.tar.gz"
      sha256 "556ddb20859cdfec8f14d25ffe3e396b8d8391e4ea5b5d8759a644acc4a080c0"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.1/gitoui-0.5.1-aarch64-unknown-linux-musl.tar.gz"
      sha256 "7c0c9ee9865854f3e679043239968951e8b5da3c4a6ba78dd8a5e0afc28b9b3b"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.1/gitoui-0.5.1-x86_64-unknown-linux-musl.tar.gz"
      sha256 "bd002803c926d82e09c74603a934af945bc3e7dbea3471aebe56a06611e31c8f"
    end
  end

  def install
    bin.install "gitoui"
  end

  test do
    assert_match "gitoui #{version}", shell_output("#{bin}/gitoui --version")
  end
end
