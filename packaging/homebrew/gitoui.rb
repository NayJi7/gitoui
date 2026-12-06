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
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.5/gitoui-0.5.5-aarch64-apple-darwin.tar.gz"
      sha256 "27ec1048c88c5040f83726394d5010702ef785eb7ebdcfda8078b72011df9cfb"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.5/gitoui-0.5.5-x86_64-apple-darwin.tar.gz"
      sha256 "cf42a70dcdef2b979d5de3314da4b7b0d48fc00d0210a0082b60968b839f13c6"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.5/gitoui-0.5.5-aarch64-unknown-linux-musl.tar.gz"
      sha256 "36a6753d7d02ce193bee35fab0a509bba446ea4a77cda1e6d0088d861eb899a5"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.5/gitoui-0.5.5-x86_64-unknown-linux-musl.tar.gz"
      sha256 "07d2fe9448570f89961ce7afcdcaf2ac253926cd42015b461e8236c5704f9fda"
    end
  end

  def install
    bin.install "gitoui"
  end

  test do
    assert_match "gitoui #{version}", shell_output("#{bin}/gitoui --version")
  end
end
