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
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.8/gitoui-0.5.8-aarch64-apple-darwin.tar.gz"
      sha256 "2d31ea698d6f789b0775a0f160ff12555d3152f3ea430a53168fa6b9a7b30033"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.8/gitoui-0.5.8-x86_64-apple-darwin.tar.gz"
      sha256 "f0dde2e97ff20b4a65fddb95bd72a9309303d237b6cdf873a856def1defbc0a8"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.8/gitoui-0.5.8-aarch64-unknown-linux-musl.tar.gz"
      sha256 "c07b6fb98d154c441c6e675f1459907fde355f32e5aab08fde26d2c23082b997"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.8/gitoui-0.5.8-x86_64-unknown-linux-musl.tar.gz"
      sha256 "d75e6b0cad9ae3768482cdd3a7e6e18a683abd7f8e0f050e9bab38afe04841bd"
    end
  end

  def install
    bin.install "gitoui"
  end

  test do
    assert_match "gitoui #{version}", shell_output("#{bin}/gitoui --version")
  end
end
