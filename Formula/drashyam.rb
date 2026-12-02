class MovieboxTui < Formula
  VERSION = "0.1.30"
  MACOS_SHA256 = "79479d3c4c582653275b9a3b0dc5c7a38252d166a9aefad652bfba81044bcb03"
  LINUX_X64_SHA256 = "5b4cb9e9d33c341aa08b67f0718c53341b4fb32ec841814683e29afdcf49a791"
  LINUX_ARM64_SHA256 = "97b576a94beef8ad3e316ef5743ecb3c7b115367d8bacb75b03eff58aeeeedb8"

  desc "Stream movies, shows, anime, and live TV from your terminal"
  homepage "https://github.com/kartik-pareek-ai/DRASHYAM"
  version VERSION
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    url "https://github.com/kartik-pareek-ai/DRASHYAM/releases/download/v#{VERSION}/DRASHYAM_macOS_Universal.tar.gz"
    sha256 MACOS_SHA256
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/kartik-pareek-ai/DRASHYAM/releases/download/v#{VERSION}/DRASHYAM_Linux_arm64.tar.gz"
      sha256 LINUX_ARM64_SHA256
    else
      url "https://github.com/kartik-pareek-ai/DRASHYAM/releases/download/v#{VERSION}/DRASHYAM_Linux_x64.tar.gz"
      sha256 LINUX_X64_SHA256
    end
  end

  def install
    bin.install "drashyam"
  end

  test do
    system "#{bin}/drashyam", "--version"
  end
end
