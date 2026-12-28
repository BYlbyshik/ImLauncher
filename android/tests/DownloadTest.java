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
    public static void main(String[] args)throws Exception {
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
