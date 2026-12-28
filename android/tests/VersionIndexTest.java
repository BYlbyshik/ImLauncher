package ru.imcraft.imlauncher;

import java.io.*;
import java.nio.file.Files;
import java.nio.charset.StandardCharsets;
import java.util.*;

public final class VersionIndexTest {
    private static int checked;
    private interface Checked { void run() throws IOException; }
    private static void require(boolean valid) {
        if(!valid)throw new AssertionError("Version check #"+(checked+1));
        checked++;
    }
    private static void invalid(Checked action) throws IOException {
        try { action.run(); throw new AssertionError("Accepted invalid input #"+(checked+1)); }
        catch(IOException expected) { checked++; }
    }
    public static void main(String[] args) throws Exception {
        String hash="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String link="https://example.org/files/bedrock.apk?download=1";
        String row="{\"version\":\"1.21.123\",\"size\":3,\"url\":\""+link+"\",\"sha256\":\""+hash+"\"}";
        String good="{\"format\":1,\"versions\":["+row+"]}";
        VersionIndex apk=VersionIndex.read(good).get(0);
        require(apk.version.equals("1.21.123"));
        require(apk.pkg.equals("com.mojang.minecraftpe"));
        require(apk.bytes==3 && apk.hash.equals(hash) && apk.url.equals(link));
        require(VersionIndex.validFile(apk.key()));
        require(apk.key().equals("pe-1.21.123-"+hash+".apk"));
        require(!VersionIndex.validFile("../"+apk.key()));
        require(!VersionIndex.validFile("/"+apk.key()));
        require(!VersionIndex.validFile(apk.key()+".partial"));
        require(!VersionIndex.validFile("loading-1234.apk"));
        require(!VersionIndex.validFile(null));
        String preview=good.replace("\"size\"", "\"package\":\"com.mojang.minecraftpreview\",\"size\"");
        require(VersionIndex.read(preview).get(0).key().startsWith("preview-"));
        invalid(()->VersionIndex.read(preview.replace("com.mojang.minecraftpreview","com.malicious.minecraftpe")));
        invalid(()->VersionIndex.read(good.replace(hash,hash.substring(2))));
        invalid(()->VersionIndex.read(good.replace(hash,hash.replace('a','z'))));
        invalid(()->VersionIndex.read(good.replace("1.21.123","../../folder")));
        invalid(()->VersionIndex.read(good.replace("1.21.123","1.21.123.apk")));
        invalid(()->VersionIndex.read(good.replace("\"size\":3","\"size\":-1")));
        invalid(()->VersionIndex.read(good.replace("\"size\":3","\"size\":2147483649")));
        invalid(()->VersionIndex.read(good.replace(row,row+","+row)));
        invalid(()->VersionIndex.read(good.replace(row,"")));
        invalid(()->VersionIndex.read(good.replace("\"format\":1","\"format\":99")));
        invalid(()->VersionIndex.read("[]"));
        invalid(()->VersionIndex.read("not json"));
        invalid(()->VersionIndex.read(null));
        invalid(()->VersionIndex.read(good.replace("https:","http:")));
        invalid(()->VersionIndex.https("file:///data/local/tmp/x.apk"));
        invalid(()->VersionIndex.https("https:///path.apk"));
        invalid(()->VersionIndex.https("https://a@example.org/private.apk"));
        invalid(()->VersionIndex.https("https://example.org:90000/path.apk"));
        invalid(()->VersionIndex.https("https://example.org/path.apk#fragment"));
        invalid(()->VersionIndex.match("1.21.1","1.21.10"));
        VersionIndex.match("1.21.1","1.21.1");
        VersionIndex.match("","1.21.10");
        VersionIndex.matchHub("1.21.80.03","1.21.80.3",VersionIndex.GAME);
        require(VersionIndex.sameHubBuild("26.71.01","1.26.71.1"));
        require(VersionIndex.sameHubBuild("27.0.22","27.0.22"));
        require(VersionIndex.sameHubBuild("1.21.80.03","1.21.80.03"));
        require(VersionIndex.sameHubBuild("1.21.80","1.21.80"));
        require(!VersionIndex.sameHubBuild(null,null));
        require(!VersionIndex.sameHubBuild("",""));
        require(!VersionIndex.sameHubBuild("1.21.80","1.21.80.03"));
        require(!VersionIndex.sameHubBuild("1.21.8","1.21.80"));
        require(!VersionIndex.sameHubBuild("26.71.01","1.26.71.10"));
        require(!VersionIndex.sameHubBuild("1.21.80.03","1.21.80.03-mod"));
        invalid(()->VersionIndex.matchHub("1.21.80.03","1.21.80.3",VersionIndex.PREVIEW));
        invalid(()->VersionIndex.matchHub("1.21.80.03","1.21.80.4",VersionIndex.GAME));
        invalid(()->VersionIndex.match("1.21.80.03","1.21.80.3"));
        require(VersionIndex.targetAllowed(33,22));
        require(!VersionIndex.targetAllowed(34,22));
        require(VersionIndex.targetAllowed(34,23));
        require(!VersionIndex.targetAllowed(35,23));
        require(VersionIndex.targetAllowed(35,24));
        VersionIndex direct=VersionIndex.direct("1.21.123","1.21.123",link,hash,"");
        require(direct.bytes==-1);
        require(direct.downloadLimit(Long.MAX_VALUE)==VersionIndex.LIMIT);
        require(direct.downloadLimit(4096)==4096);
        require(VersionIndex.direct("","1.21.123",link,hash,"3").downloadLimit(4)==3);
        require(direct.visible("1.21.123","") && direct.visible("","1.21.1"));
        require(!direct.visible("1.21.1",""));
        require(!direct.visible("1.21.12","1.21"));
        require(!direct.visible("1.21.123.01",""));
        invalid(()->VersionIndex.direct("1.21.1","1.21.123",link,hash,""));
        invalid(()->VersionIndex.direct("","1.21.123",link,hash,"-1"));
        invalid(()->VersionIndex.direct("","1.21.123",link,hash,"0"));
        invalid(()->VersionIndex.direct("","1.21.123",link,hash,"2147483649"));
        invalid(()->VersionIndex.direct("","1.21.123",link,hash,"100 MB"));
        invalid(()->VersionIndex.direct("","1.21.123",link,"",""));
        invalid(()->VersionIndex.direct("","1.21.123","http://example.org/a.apk",hash,""));
        invalid(()->direct.downloadLimit(0));
        invalid(()->apk.downloadLimit(2));
        File dir=Files.createTempDirectory("version-index-test-").toFile();
        File file=new File(dir,apk.key());
        try {
            Files.write(file.toPath(),"abc".getBytes(StandardCharsets.US_ASCII));
            require(VersionIndex.checksum(file,apk).equals(hash));
            require(VersionIndex.checksum(file,direct).equals(hash));
            require(VersionIndex.local(file).key().equals(apk.key()));
            Files.write(file.toPath(),"zzz".getBytes(StandardCharsets.US_ASCII));
            invalid(()->VersionIndex.checksum(file,apk));
            invalid(()->VersionIndex.checksum(file,direct));
            Files.write(file.toPath(),new byte[]{1,2});
            invalid(()->VersionIndex.checksum(file,apk));
            Thread.currentThread().interrupt();
            try { invalid(()->VersionIndex.checksum(file,null)); }
            finally {Thread.interrupted();}
        } finally {
            Files.deleteIfExists(file.toPath());
            Files.deleteIfExists(dir.toPath());
        }
        System.out.println("VersionIndex: "+checked+" checks passed");
    }
}
