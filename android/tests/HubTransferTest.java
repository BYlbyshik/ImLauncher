package ru.imcraft.imlauncher;

import java.io.*;
import java.net.*;
import java.nio.file.*;
import java.security.cert.Certificate;
import java.util.Arrays;
import javax.net.ssl.HttpsURLConnection;

/** Isolated JVM with fake HTTPS responses. No access to the site, Android or any game file. */
public final class HubTransferTest {
    private static final String PAGE="https://mcpehub.org/engine/dlfile.php?id=12";
    private static final String FILE="https://mcpehub.org/engine/getfile.php?id=12";
    private static byte[] body;
    private static String next;
    private static int checked,opens,delta;

    private static final class Response extends HttpsURLConnection {
        Response(URL url){super(url);}
        public void connect(){}
        public void disconnect(){}
        public boolean usingProxy(){return false;}
        public String getCipherSuite(){return "TEST";}
        public Certificate[] getLocalCertificates(){return null;}
        public Certificate[] getServerCertificates(){return null;}
        public int getResponseCode() {
            if(getInstanceFollowRedirects() || !PAGE.equals(getRequestProperty("Referer")))
                throw new AssertionError("Wrong redirect or referer policy");
            return next==null || next.equals(url.toExternalForm()) && next.contains("//dl1.") ? 200 : 302;
        }
        public String getHeaderField(String key){return "Location".equals(key)?next:null;}
        public long getContentLengthLong(){return body.length+delta;}
        public InputStream getInputStream(){return new ByteArrayInputStream(body);}
    }
    private static void require(boolean cond) {
        if(!cond) throw new AssertionError("Check "+checked);
        checked++;
    }
    private static void rejected(File output,String url,String page,long max,Download.Progress progress) throws IOException {
        try {
            Download.hubApk(url,page,output,max,progress);
            throw new AssertionError("Unexpected successful transfer");
        }catch(IOException expected){require(!output.exists());}
    }
    public static void main(String[] args) throws Exception {
        URL.setURLStreamHandlerFactory(s->!"https".equals(s)?null:new URLStreamHandler(){
            protected URLConnection openConnection(URL u) {
                if(!("mcpehub.org".equals(u.getHost()) || "dl1.mcpehub.org".equals(u.getHost())) || u.getPort()!=-1)throw new AssertionError(u);
                opens++;
                return new Response(u);
            }
        });
        File dir=Files.createTempDirectory("hub-apk").toFile();
        File output=new File(dir,"test.apk");
        try {
            body=new byte[128001];body[0]=80;body[1]=75;body[2]=3;body[3]=4;
            int max=body.length;
            long[] got={0};
            require(Download.hubApk(FILE,PAGE,output,max,(n,len)->got[0]=n)==max);
            require(opens==1 && got[0]==max && Arrays.equals(Files.readAllBytes(output.toPath()),body));
            Files.delete(output.toPath());
            rejected(output,FILE,PAGE,max-1,null);
            rejected(output,FILE,PAGE,max,(n,len)->{if(n>0)throw new InterruptedIOException();});
            delta=1;
            rejected(output,FILE,PAGE,max+1,null);
            delta=0;
            body="<html>temporary error</html>".getBytes("UTF-8");
            rejected(output,FILE,PAGE,max,null);
            body=new byte[]{80,75,3};
            rejected(output,FILE,PAGE,max,null);
            opens=0;
            for(String bad:new String[]{"https://mcpehub.org.example.org/a","https://user@mcpehub.org/a",
                    "https://mcpehub.org:444/a","https://mcpehub.org/a#other","http://mcpehub.org/a"}){
                rejected(output,bad,PAGE,max,null);
                rejected(output,FILE,bad,max,null);
            }
            require(opens==0);
            for(String bad:new String[]{"//example.org/file","http://mcpehub.org/a","https://mcpehub.org:83/file"}){
                next=bad;
                rejected(output,FILE,PAGE,max,null);
            }
            require(opens==3);
            next=FILE;
            rejected(output,FILE,PAGE,max,null);
            require(opens==9);
            body=new byte[]{80,75,3,4,0};
            String cdn=FILE.replace("//mcpehub.","//dl1.mcpehub.");
            next=null;
            require(Download.hubApk(cdn,PAGE,output,max,null)==body.length);
            Files.delete(output.toPath());
            require(Download.file(cdn+"&v=12345",PAGE,output,max,null)==body.length);
            Files.delete(output.toPath());
            next=cdn;
            require(Download.hubApk(FILE,PAGE,output,max,null)==body.length);
            Files.delete(output.toPath());
            opens=0;
            for (String bad : new String[] {cdn+"3",cdn.replace("dl1.","dl1.other."),cdn+"#fragment",
                cdn+"&next=other",cdn.replace("https:", "http:"),cdn.replace("getfile","dlfile")}) {
                next=bad;
                rejected(output,FILE,PAGE,max,null);
                try { Download.file(FILE,PAGE,output,max,null); throw new AssertionError("Unexpected content redirect"); }
                catch(IOException expected) { require(!output.exists()); }
            }
            require(opens==12);
        }finally{
            Files.deleteIfExists(output.toPath());Files.deleteIfExists(dir.toPath());
        }
        System.out.println("HubTransfer: "+checked+" checks passed");
    }
}
