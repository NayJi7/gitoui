# Homebrew formula for gitoui, served from the NayJi7/homebrew-tap repository:
#
#   brew install nayji7/tap/gitoui
#
# Installs the prebuilt release binaries (Linux uses the static musl builds).
# On every release, bump the version in the four URLs and the four sha256
# values from the release's checksum.txt.
class Gitoui < Formula
  desc "Terminal Git client with an image-rendered commit graph and GitHub PRs"
  homepage "https://gitoui.nayji7.xyz/"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.6/gitoui-0.5.6-aarch64-apple-darwin.tar.gz"
      sha256 "9c545e42e7a0038fc7d48465eaac1b7281f21422543ee19fec285c74348f5519"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.6/gitoui-0.5.6-x86_64-apple-darwin.tar.gz"
      sha256 "09b290764ea8b8b74d0b8bff0ed3b4cbf5107153bbf4f03b9afa4ca257a79f54"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.6/gitoui-0.5.6-aarch64-unknown-linux-musl.tar.gz"
      sha256 "a3744833a55677e5bb35ad01fc35f28a3bd41d075d30e8118aa1cd9c46d3c7e5"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.6/gitoui-0.5.6-x86_64-unknown-linux-musl.tar.gz"
      sha256 "be87d68da75466d395968e95be808dc291c4597456adf99cd15f3527e505707c"
    end
  end

  def install
    bin.install "gitoui"
  end

  test do
    assert_match "gitoui #{version}", shell_output("#{bin}/gitoui --version")
  end
end
