package ru.imcraft.imlauncher;
import java.io.*;
import java.net.URL;
import java.util.Arrays;

public final class DownloadTest {
    private static int checked;
    interface Task {void run() throws IOException;}
    private static void reject(Task task)throws IOException {
        try{task.run();throw new AssertionError("Unexpected success");}
        catch(IOException expected){checked++;}
    }
    private static void githubUrls() throws IOException {
        String api = "https://api.github.com/repos/BYlbyshik/ImLauncher/releases?per_page=50";
        String apk = "https://github.com/BYlbyshik/ImLauncher/releases/download/android-v0.3.1/ImLauncher-Android-0.3.1-beta.apk";
        String cdn = "https://release-assets.githubusercontent.com/github-production-release-asset/file?sig=example";
        Download.checkGithubApi(new URL(api)); checked++;
        Download.checkGithubAsset(new URL(apk), false); checked++;
        Download.checkGithubAsset(new URL(apk.replace("-beta", "")), false); checked++;
        Download.checkGithubAsset(new URL(cdn), true); checked++;
        Download.checkGithubAsset(new URL(cdn.replace("release-assets.", "objects.")), true); checked++;
        reject(() -> Download.checkGithubApi(new URL(cdn)));
        reject(() -> Download.checkGithubApi(new URL(api.replace("api.github.com", "api.github.com.example.org"))));
        reject(() -> Download.checkGithubApi(new URL(api.replace("api.github.com", "api.github.com:8443"))));
        reject(() -> Download.checkGithubApi(new URL(api.replace("https:", "http:"))));
        for (String invalid : new String[]{cdn, api, apk + "?download=1", apk + "#fragment",
                apk.replace("github.com", "github.com:8000"), apk.replace("https://", "https://user@"),
                apk.replace("BYlbyshik", "other"), apk.replace("ImLauncher/", "other/"),
                apk.replace("android-v0.3.1", "android-v0.3.2"), apk.replace("-beta.apk", ".exe")}) {
            reject(() -> Download.checkGithubAsset(new URL(invalid), false));
        }
        for (String invalid : new String[]{apk, api, cdn.replace("https:", "http:"),
                cdn.replace("release-assets.", "raw."), cdn.replace(".com/", ".com.example.org/"),
                cdn.replace(".com/", ".com:8080/"), cdn.replace("https://", "https://user@"),
                cdn + "#fragment", "https://mcpehub.org/file.apk"}) {
            reject(() -> Download.checkGithubAsset(new URL(invalid), true));
        }
    }
    public static void main(String[] args)throws Exception {
        githubUrls();
        byte[] content=new byte[128001];
        Arrays.fill(content,(byte)93);
        for(long size:new long[]{-1L,content.length}){
            ByteArrayOutputStream out=new ByteArrayOutputStream();
            long[] progress={-1,-1};
            long read=Download.copy(new ByteArrayInputStream(content),out,size,content.length,
                (now,total)->{progress[0]=now;progress[1]=total;});
            if(read!=content.length||progress[0]!=read||progress[1]!=size||
                !Arrays.equals(content,out.toByteArray()))throw new AssertionError();
            checked++;
        }
        reject(()->Download.copy(new ByteArrayInputStream(content),new ByteArrayOutputStream(),content.length+1,200000,null));
        reject(()->Download.copy(new ByteArrayInputStream(content),new ByteArrayOutputStream(),-1,40000,null));
        reject(()->Download.copy(new ByteArrayInputStream(content),new ByteArrayOutputStream(),content.length,40000,null));
        reject(()->Download.copy(new ByteArrayInputStream(new byte[0]),new ByteArrayOutputStream(),-1,40000,null));
        reject(()->Download.copy(new ByteArrayInputStream(content),new ByteArrayOutputStream(),-1,200000,(done,total)->{throw new IOException();}));
        Thread.currentThread().interrupt();
        try {reject(()->Download.copy(new ByteArrayInputStream(content),new ByteArrayOutputStream(),-1,200000,null));}
        finally { Thread.interrupted(); }
        reject(()->Download.check(new URL("file:///local.apk")));
        reject(()->Download.check(new URL("http://example.org/pack")));
        reject(()->Download.check(new URL("https://example.org@somewhere.invalid/")));
        Download.check(new URL("https://mcpehub.org/maps/"));
        System.out.println("Download: "+(++checked)+" checks passed");
    }
}
